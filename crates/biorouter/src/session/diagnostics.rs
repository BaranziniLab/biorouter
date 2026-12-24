use crate::config::base::Config;
use crate::config::extensions::get_enabled_extensions;
use crate::config::paths::Paths;
use crate::logging::has_current_format;
use crate::providers::utils::LOGS_TO_KEEP;
use crate::scheduler::{belongs_to_private_work, ScheduledJob};
use crate::session::session_manager::{
    crew_restricts, ModelUsageRow, UsageTotals, CREW_EXPORT_REFUSAL,
};
use crate::session::SessionManager;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::io::Write;
use utoipa::ToSchema;
use zip::write::FileOptions;
use zip::ZipWriter;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemInfo {
    pub app_version: String,
    pub os: String,
    pub os_version: String,
    pub architecture: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub enabled_extensions: Vec<String>,
}

impl SystemInfo {
    pub fn collect() -> Self {
        let config = Config::global();
        let provider = config.get_biorouter_provider().ok();
        let model = config.get_biorouter_model().ok();
        let enabled_extensions = get_enabled_extensions()
            .into_iter()
            .map(|ext| ext.name().to_string())
            .collect();

        Self {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            os_version: sys_info::os_release().unwrap_or_else(|_| "unknown".to_string()),
            architecture: std::env::consts::ARCH.to_string(),
            provider,
            model,
            enabled_extensions,
        }
    }

    /// `system.txt` for a bundle about one chat. `chat_provider` and `chat_model` are the
    /// pair the chat itself is bound to, either of which it may not have recorded.
    ///
    /// ⚠ The machine's configured pair is labelled as the default it is (W1-30). It was the
    /// only pair, printed as plain "Provider:", and for a chat bound to another provider (a
    /// Claude Code chat on a machine configured for Versa) that named a provider the report is
    /// not about.
    pub fn to_text(&self, chat_provider: Option<&str>, chat_model: Option<&str>) -> String {
        format!(
            "App Version: {}\n\
             OS: {}\n\
             OS Version: {}\n\
             Architecture: {}\n\
             Chat provider: {}\n\
             Chat model: {}\n\
             Configured default provider: {}\n\
             Configured default model: {}\n\
             Enabled Extensions: {}\n\
             Timestamp: {}\n",
            self.app_version,
            self.os,
            self.os_version,
            self.architecture,
            chat_provider.unwrap_or("not recorded"),
            chat_model.unwrap_or("not recorded"),
            self.provider.as_deref().unwrap_or("unknown"),
            self.model.as_deref().unwrap_or("unknown"),
            self.enabled_extensions.join(", "),
            chrono::Utc::now().to_rfc3339()
        )
    }
}

pub fn get_system_info() -> SystemInfo {
    SystemInfo::collect()
}

/// Token accounting for one session plus month-to-date totals, so a future
/// "my dashboard says N but Biorouter shows M" report is self-diagnosing.
///
/// The crux of issue #1: the chat headline used to show the LAST TURN's
/// `total_tokens` (context-window occupancy) while the vendor bills the
/// ACCUMULATED sum across every turn. This bundle records both, per model, plus
/// the cache buckets, so the two numbers can be reconciled without re-running.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UsageDiagnostics {
    pub session_id: String,
    /// Last turn's context-window occupancy (what the old headline showed).
    pub last_turn_total_tokens: Option<i32>,
    pub last_turn_input_tokens: Option<i32>,
    pub last_turn_output_tokens: Option<i32>,
    /// Lifetime accumulated counters. New events are billed totals; legacy
    /// databases can contain context totals, so the ledger summary is authoritative.
    pub accumulated_total_tokens: Option<i64>,
    pub accumulated_input_tokens: Option<i64>,
    pub accumulated_output_tokens: Option<i64>,
    /// Cache tokens summed over this session's turns.
    pub session_cache_read_tokens: Option<i64>,
    pub session_cache_creation_tokens: Option<i64>,
    /// Per-`(model, provider)` breakdown for this session.
    pub per_model: Vec<ModelUsageRow>,
    /// Current local month, `YYYY-MM`.
    pub month: String,
    pub month_to_date: UsageTotals,
    pub all_time: UsageTotals,
}

impl UsageDiagnostics {
    pub async fn collect(
        session_manager: &SessionManager,
        session_id: &str,
    ) -> anyhow::Result<Self> {
        let session = session_manager.get_session(session_id, false).await?;
        let per_model = session_manager.get_session_model_usage(session_id).await?;
        let summary = session_manager.get_usage_summary().await?;

        let session_cache_read_tokens = per_model
            .iter()
            .try_fold(0_i64, |sum, row| Some(sum + row.cache_read_tokens?));
        let session_cache_creation_tokens = per_model
            .iter()
            .try_fold(0_i64, |sum, row| Some(sum + row.cache_creation_tokens?));

        Ok(Self {
            session_id: session_id.to_string(),
            last_turn_total_tokens: session.total_tokens,
            last_turn_input_tokens: session.input_tokens,
            last_turn_output_tokens: session.output_tokens,
            accumulated_total_tokens: session.accumulated_total_tokens,
            accumulated_input_tokens: session.accumulated_input_tokens,
            accumulated_output_tokens: session.accumulated_output_tokens,
            session_cache_read_tokens,
            session_cache_creation_tokens,
            per_model,
            month: summary.month,
            month_to_date: summary.month_to_date,
            all_time: summary.all_time,
        })
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("Session: {}\n\n", self.session_id));
        out.push_str("Last turn (context-window occupancy, NOT the billed total):\n");
        out.push_str(&format!(
            "  total={}  input={}  output={}\n\n",
            opt_i32(self.last_turn_total_tokens),
            opt_i32(self.last_turn_input_tokens),
            opt_i32(self.last_turn_output_tokens),
        ));
        out.push_str("Accumulated session counters (legacy rows may use context totals):\n");
        out.push_str(&format!(
            "  total={}  input={}  output={}\n",
            opt_i64(self.accumulated_total_tokens),
            opt_i64(self.accumulated_input_tokens),
            opt_i64(self.accumulated_output_tokens),
        ));
        out.push_str(&format!(
            "  cache_read={}  cache_creation={}\n\n",
            opt_i64(self.session_cache_read_tokens),
            opt_i64(self.session_cache_creation_tokens),
        ));

        out.push_str("Per-model (this session):\n");
        for row in &self.per_model {
            out.push_str(&format!(
                "  {} / {}: input={} output={} cache_read={} cache_creation={} total={} turns={} cost={}\n",
                row.provider.as_deref().unwrap_or("unknown"),
                row.model_id.as_deref().unwrap_or("unknown"),
                row.input_tokens,
                row.output_tokens,
                opt_i64(row.cache_read_tokens),
                opt_i64(row.cache_creation_tokens),
                opt_i64(row.total_tokens),
                row.turns,
                row_cost_text(row),
            ));
        }
        out.push_str(&session_cost_text(&self.per_model));

        out.push_str(&format!("\nMonth-to-date ({}):\n", self.month));
        out.push_str(&totals_text(&self.month_to_date));
        out.push_str("\nAll-time:\n");
        out.push_str(&totals_text(&self.all_time));
        out
    }
}

/// One per-model row's server-priced cost.
fn row_cost_text(row: &ModelUsageRow) -> String {
    match row.cost {
        None => "unpriced".to_string(),
        Some(cost) => {
            let mut text = format!("${cost:.4}");
            if row.cost_is_partial {
                text.push_str(" (lower bound)");
            }
            if row.long_context_turns > 0 {
                text.push_str(&format!(
                    " ({} at the long-context rate)",
                    row.long_context_turns
                ));
            }
            text
        }
    }
}

/// The session's cost: the sum of its per-model costs, priced per request
/// (cache buckets and the long-context tier included), with what makes it a
/// lower bound and how many requests paid a long-context rate.
fn session_cost_text(per_model: &[ModelUsageRow]) -> String {
    let priced: Vec<f64> = per_model.iter().filter_map(|row| row.cost).collect();
    if priced.is_empty() {
        return "Session cost: unpriced\n".to_string();
    }
    let total: f64 = priced.iter().sum();
    let partial = per_model
        .iter()
        .any(|row| row.cost.is_none() || row.cost_is_partial);
    let long_context: i64 = per_model.iter().map(|row| row.long_context_turns).sum();
    let mut line = format!("Session cost: ${total:.4}");
    if partial {
        line.push_str(" (lower bound; part of the usage is unpriced or has no cache rate)");
    }
    if long_context > 0 {
        line.push_str(&format!(
            "; long-context tier applied to {long_context} request(s)"
        ));
    }
    line.push('\n');
    line
}

fn opt_i32(v: Option<i32>) -> String {
    v.map_or_else(|| "-".to_string(), |n| n.to_string())
}

fn opt_i64(v: Option<i64>) -> String {
    v.map_or_else(|| "-".to_string(), |n| n.to_string())
}

fn totals_text(t: &UsageTotals) -> String {
    let cost = t.cost.map_or_else(
        || "unpriced".to_string(),
        |c| {
            let flag = match (t.has_unpriced, t.cost_excludes_cache) {
                (true, true) => " (known subtotal; unpriced usage and cache excluded)",
                (true, false) => " (known subtotal; some usage unpriced)",
                (false, true) => " (known subtotal; cache excluded)",
                (false, false) => "",
            };
            format!("${c:.4}{flag}")
        },
    );
    format!(
        "  input={} output={} cache_read={} cache_creation={} total={} turns={} cost={}\n",
        t.input_tokens,
        t.output_tokens,
        opt_i64(t.cache_read_tokens),
        opt_i64(t.cache_creation_tokens),
        opt_i64(t.total_tokens),
        t.turns,
        cost,
    )
}

/// The session a `llm_request.*.jsonl` names in its header line, if any.
///
/// `RequestLog::start` writes that header first and always (see
/// `crate::providers::utils::RequestLog`). `None` means the file predates that
/// header, is not JSONL, or was opened outside a scoped session — in every one
/// of those cases the file's provenance is unknown.
fn log_session_id(contents: &str) -> Option<String> {
    let header: serde_json::Value = serde_json::from_str(contents.lines().next()?).ok()?;
    header.get("session_id")?.as_str().map(str::to_string)
}

/// Whether a log file may be shipped in the bundle for `session_id`.
///
/// **Fail-closed on purpose.** An unattributable log is excluded rather than
/// included: the bundle is emailed to a third party, so "I could not tell whose
/// conversation this was" has to mean "do not send it". The previous rule —
/// newest ten files, whoever produced them — put another chat's prompts into a
/// bug report about this one.
fn log_belongs_to_session(contents: &str, session_id: &str) -> bool {
    log_session_id(contents).is_some_and(|id| id == session_id)
}

/// Does this key name a credential? Matched case-insensitively on a substring,
/// so `SPOKEAGENT_PASSCODE`, `api_key` and `GITHUB_TOKEN` all hit.
///
/// Deliberately broad: over-redacting a bundle costs a support engineer one
/// follow-up question, under-redacting one mails a working credential to an
/// inbox and, for a GitHub issue, to the public.
fn is_secret_key(key: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "key",
        "token",
        "secret",
        "password",
        "passcode",
        "passwd",
        "credential",
        "auth",
        "cookie",
        "session",
        "signature",
        "private",
    ];
    let key = key.to_ascii_lowercase();
    NEEDLES.iter().any(|needle| key.contains(needle))
}

const REDACTED: &str = "[redacted by diagnostics bundle]";

/// Replace credential-shaped values in `config.yaml` before it is zipped.
///
/// Two rules, because extension entries need both: any value whose key looks
/// like a credential, and **every** value inside an `envs` map (a `.brxt`
/// install writes the extension's environment straight into the config entry,
/// and `CDW_USERNAME` names a person while matching no credential needle).
///
/// A file that does not parse is replaced wholesale rather than passed through:
/// the fallback for "I could not inspect this" is not "send it anyway".
fn redact_config_yaml(raw: &str) -> String {
    let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(raw) else {
        return "# config.yaml was omitted from this bundle: it could not be parsed as YAML,\n\
                # so its values could not be checked for credentials.\n"
            .to_string();
    };
    redact_yaml_value(&mut doc, false);
    serde_yaml::to_string(&doc).unwrap_or_else(|_| {
        "# config.yaml was omitted from this bundle: it could not be re-serialized.\n".to_string()
    })
}

fn redact_yaml_value(value: &mut serde_yaml::Value, redact_every_leaf: bool) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            let keys: Vec<serde_yaml::Value> = map.keys().cloned().collect();
            for key in keys {
                let key_str = key.as_str().unwrap_or_default().to_string();
                let Some(child) = map.get_mut(&key) else {
                    continue;
                };
                if redact_every_leaf || is_secret_key(&key_str) {
                    *child = serde_yaml::Value::String(REDACTED.to_string());
                    continue;
                }
                // A `.brxt` install writes the extension's whole environment
                // here; treat all of it as credential material.
                redact_yaml_value(child, key_str.eq_ignore_ascii_case("envs"));
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items {
                redact_yaml_value(item, redact_every_leaf);
            }
        }
        _ => {}
    }
}

/// The session's own request logs, newest first, capped at [`LOGS_TO_KEEP`].
///
/// Split out of [`generate_diagnostics`] to keep that function under the
/// `too_many_lines` baseline, and because the walk is the one part of the
/// bundle with a moving target underneath it: `flush_request_log` rotates
/// these files while this reads them.
type ZipOut<'a> = ZipWriter<Cursor<&'a mut Vec<u8>>>;

/// How many bytes of component (`cli/`, `server/`) log the bundle will carry.
///
/// A daemon that has been up for a week writes megabytes; the tail is where the
/// failure being reported is, and a report nobody can open helps nobody.
const COMPONENT_LOG_BUDGET_BYTES: usize = 256 * 1024;

/// How many of a component's newest log files the bundle looks through for warnings, and how many it
/// ships. More than one, because every command and every ACP client writes a file of its own, and the
/// newest is often the very command that makes the bundle, which has nothing to say.
const COMPONENT_LOG_FILES_READ: usize = 40;
const COMPONENT_LOG_FILES_SHIPPED: usize = 5;

/// How much of the end of one log file is read. A file can be five times this.
const COMPONENT_LOG_TAIL_BYTES: u64 = 4 * 1024 * 1024;

/// Which component log directories are swept, and what each is called in the
/// bundle. `debug/` is deliberately absent: it is written only under an
/// explicit debug flag and carries whole payloads.
const COMPONENT_LOG_DIRS: &[&str] = &["cli", "server"];

/// The outcome of the request-log sweep, so [`generate_diagnostics`] can say
/// which of the two very different "no logs" situations happened.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RequestLogSweep {
    /// Files written into the bundle.
    shipped: usize,
    /// Files that existed but named a different session, or named none at all.
    /// ⚠ This is the number that used to be invisible. A bundle with no logs
    /// read identically whether the machine had never made a request or whether
    /// every log on it was unattributable — and the second was the normal case.
    excluded: usize,
    /// The sweep never ran, because the chat's own text is left out. See
    /// [`why_the_chat_is_left_out`].
    withheld: bool,
}

/// What [`push_component_logs`] did with the logs it found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ComponentLogSweep {
    /// Files written into the bundle.
    shipped: usize,
    /// Files an earlier version of Biorouter wrote, which are not read past their first line.
    older: usize,
}

/// The files of a bundle that hold a chat's own text.
const WITHHELD: &str = "session.json and this chat's request logs (logs/*.jsonl): withheld";

/// What a bundle may hold of what was said in the chats on this computer.
///
/// The caller decides it before the bundle is made. For a private chat that
/// decision is [`SessionManager::authorize_export`]'s and nobody else's: a
/// bundle holds the transcript, so making one is an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticsScope {
    /// The chat, and every schedule on this computer. For a request that
    /// carries the person's proof from the desktop app.
    Everything,
    /// The chat, and every schedule except those another private chat made.
    TheChat,
    /// A report without the chat's own text. The sentence says why, and it goes
    /// into `collection-notes.txt` as it is. The schedules a private chat made
    /// stay out as well, this chat's included: each holds the prompt it was
    /// given.
    WithoutTheChat(String),
}

/// Why this chat's own text stays out of the bundle, or `None` when it ships.
///
/// Crew's answer first. It holds for every caller, so it is the reason a reader
/// needs even when the caller had one of its own.
fn why_the_chat_is_left_out(
    scope: &DiagnosticsScope,
    session_id: &str,
    crew_restricts: anyhow::Result<bool>,
) -> Option<String> {
    crew_withholding(session_id, crew_restricts).or_else(|| match scope {
        DiagnosticsScope::WithoutTheChat(why) => Some(format!("{WITHHELD}. {why}")),
        DiagnosticsScope::Everything | DiagnosticsScope::TheChat => None,
    })
}

/// Why a Crew grant keeps this chat's own content out of the bundle, or `None`
/// when no grant does.
///
/// A diagnostics bundle is an export: `session.json` is the transcript, and the
/// chat's `llm_request.*.jsonl` files would be its full request payloads under
/// `PayloadPolicy::Full`, which for a Crew chat means the agent-only
/// `<crew_context>` message and every `crew__` result. No provider writes that
/// form today, and the answer here is the same if one does: a chat a Crew grant
/// restricts gets neither, as at every export door, and the note says so, so
/// whoever reads the report does not conclude the chat was empty.
///
/// ⚠ Fails closed. A registry that cannot be read withholds exactly what a
/// grant would: "could not check" is never "no grant". The rest of the bundle
/// still ships, because a bug report without the transcript is still a report.
fn crew_withholding(session_id: &str, restricts: anyhow::Result<bool>) -> Option<String> {
    match restricts {
        Ok(false) => None,
        Ok(true) => Some(format!(
            "{WITHHELD}, because a Crew grant restricts session '{session_id}'. \
             {CREW_EXPORT_REFUSAL}"
        )),
        Err(error) => Some(format!(
            "{WITHHELD}, because whether a Crew grant restricts session '{session_id}' could \
             not be checked ({error:#}). Nothing of this chat's own content ships until that \
             check succeeds."
        )),
    }
}

fn push_session_logs(
    zip: &mut ZipOut<'_>,
    options: FileOptions,
    logs_dir: &std::path::Path,
    session_id: &str,
    notes: &mut Vec<String>,
) -> anyhow::Result<RequestLogSweep> {
    let mut sweep = RequestLogSweep::default();
    let mut log_files: Vec<_> = match fs::read_dir(logs_dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "jsonl")
            })
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            notes.push(format!(
                "logs: could not list {}: {error}",
                logs_dir.display()
            ));
            Vec::new()
        }
    };

    log_files.sort_by_key(|e| e.metadata().ok().and_then(|m| m.modified().ok()));

    // Newest first, but only this session's logs — see
    // `log_belongs_to_session`. `take(LOGS_TO_KEEP)` on the *unfiltered*
    // list is what shipped other chats' prompts: the ten newest files on
    // this machine have nothing to do with the session being reported.
    for entry in log_files.iter().rev() {
        if sweep.shipped == LOGS_TO_KEEP {
            break;
        }
        let path = entry.path();
        // A log that rotated out from under this walk is not a reason to
        // lose the whole report; note it and take the next one.
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                notes.push(format!("logs: could not read {}: {error}", path.display()));
                continue;
            }
        };
        if !log_belongs_to_session(&String::from_utf8_lossy(&bytes), session_id) {
            sweep.excluded += 1;
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        zip.start_file(format!("logs/{}", name), options)?;
        zip.write_all(&bytes)?;
        sweep.shipped += 1;
    }
    Ok(sweep)
}

/// Is this tracing line one the bundle may carry?
///
/// The component logs are the daemon's own, shared by every session on the
/// machine, so the rule that governs the request logs — ship only what this
/// session produced — cannot be applied: a tracing line names no session.
///
/// The line drawn instead is by LEVEL. `WARN` and `ERROR` are where a failure
/// announces itself, and the tracing layer emits them for control-flow events:
/// an extension that would not load, a provider that returned 429, a path that
/// could not be read. `INFO`/`DEBUG`/`TRACE` are where content goes — a request
/// body, a tool's output, a prompt fragment — and shipping those would put
/// another chat's material into a report about this one, which is exactly the
/// defect `log_belongs_to_session` exists to prevent.
///
/// ⚠ A WARN/ERROR line can still quote a path or an identifier, so this is a
/// large reduction in exposure, not a redactor. The bundle is saved to disk by
/// a native dialog and attached by the user deliberately; the *issue body* the
/// bug-report tool posts is scrubbed separately and never carries these lines.
///
/// The answer is the line as it ships, in one shape for both kinds of log:
///
/// ```text
/// 2026-09-05T17:34:53.579160Z  WARN biorouter::…: message          the daemon's text
/// {"timestamp":"…","level":"WARN","fields":{…},"target":"…",…}     the CLI's and ACP's JSON
/// ```
///
/// ⚠ The spans a line was written inside never ship: a span carries the arguments of the function it
/// is on. Nor does a library warning that quotes a tool's error, which a log holds when `RUST_LOG`
/// asked for it (see [`crate::logging::LIBRARY_DIRECTIVES`]).
fn diagnostic_line(line: &str) -> Option<String> {
    shipped_form(line).filter(|line| !line.contains(" WARN rmcp::service: "))
}

fn shipped_form(line: &str) -> Option<String> {
    if line.starts_with('{') {
        return diagnostic_json_line(line);
    }
    let (time, rest) = line.split_once('Z')?;
    let rest = rest.trim_start();
    let level = ["WARN", "ERROR"]
        .into_iter()
        .find(|level| rest.starts_with(level))?;
    let event = rest.get(level.len()..)?.trim_start();
    // `span{field=value}:inner{…}: target: message`. The target of a line outside any span comes
    // before its first brace, and is followed by a colon and a space.
    let in_a_span = event
        .split_once('{')
        .is_some_and(|(before, _)| !before.contains(": "));
    let event = if in_a_span {
        // The last place a span can end. A message that holds the same characters loses its start,
        // which is the side to err on.
        event
            .rsplit_once("}: ")
            .map_or("(not shown)", |(_, event)| event)
    } else {
        event
    };
    Some(format!("{time}Z {level:>5} {event}"))
}

/// [`shipped_form`] for a line of the JSON log the command line and ACP write.
fn diagnostic_json_line(line: &str) -> Option<String> {
    // Asked of the text first: most lines are DEBUG, and one can be long.
    if !line.contains("\"WARN\"") && !line.contains("\"ERROR\"") {
        return None;
    }
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| event.get(key).and_then(serde_json::Value::as_str);
    let level = text("level").filter(|level| matches!(*level, "WARN" | "ERROR"))?;
    let mut out = format!(
        "{} {level:>5} {}:",
        text("timestamp").unwrap_or("-"),
        text("target").unwrap_or("-")
    );
    let fields = event.get("fields").and_then(serde_json::Value::as_object);
    // The message first, as the daemon's text has it. It stays on one line.
    if let Some(message) = fields.and_then(|fields| fields.get("message")?.as_str()) {
        out.push_str(&format!(" {}", message.replace('\n', "\\n")));
    }
    for (name, value) in fields.into_iter().flatten() {
        if name != "message" {
            out.push_str(&format!(" {name}={value}"));
        }
    }
    Some(out)
}

/// The tail of the newest `cli/` and `server/` logs, filtered to WARN/ERROR.
///
/// `cli/` holds what `biorouter` writes, ACP's log included (`…-acp.log`).
///
/// A log an earlier version wrote stays out whole, because a warning in it can quote a chat, a file
/// or a setting. Logs are kept for two weeks, so such a log can still be there after an update.
///
/// ⚠ **These were absent from every bundle ever produced**, and not by policy:
/// the sweep above walks the ROOT of `logs/` for `*.jsonl` only, so
/// `logs/server/<date>/*.log` and `logs/cli/<date>/*.log` were never candidates.
/// The daemon's own startup failures, extension-load errors and provider errors
/// — the first thing anyone reading a bug report looks for — were in neither the
/// bundle nor the notes.
fn push_component_logs(
    zip: &mut ZipOut<'_>,
    options: FileOptions,
    logs_dir: &std::path::Path,
    notes: &mut Vec<String>,
) -> anyhow::Result<ComponentLogSweep> {
    let mut sweep = ComponentLogSweep::default();
    for component in COMPONENT_LOG_DIRS {
        let mut budget = COMPONENT_LOG_BUDGET_BYTES;
        let mut from_here = 0usize;
        let mut unreadable = |path: &std::path::Path, error| {
            notes.push(format!(
                "logs/{component}: could not read {}: {error}",
                path.display()
            ));
        };
        let mut newest = newest_component_logs(&logs_dir.join(component));
        newest.retain(|path| match has_current_format(path) {
            Ok(current) => {
                sweep.older += usize::from(!current);
                current
            }
            Err(error) => {
                unreadable(path, error);
                false
            }
        });
        for path in newest.iter().take(COMPONENT_LOG_FILES_READ) {
            if from_here == COMPONENT_LOG_FILES_SHIPPED || budget == 0 {
                break;
            }
            let raw = match read_tail(path, COMPONENT_LOG_TAIL_BYTES) {
                Ok(raw) => raw,
                Err(error) => {
                    unreadable(path, error);
                    continue;
                }
            };
            let filtered = tail_diagnostic_lines(&raw, budget);
            if filtered.is_empty() {
                continue;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{component}.log"));
            zip.start_file(format!("logs/{component}/{name}"), options)?;
            zip.write_all(filtered.as_bytes())?;
            budget = budget.saturating_sub(filtered.len());
            from_here += 1;
        }
        sweep.shipped += from_here;
    }
    Ok(sweep)
}

/// The last `limit` bytes of a file, from the start of a line.
fn read_tail(path: &std::path::Path, limit: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let skipped = file.metadata()?.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(skipped))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if skipped == 0 {
        return Ok(text);
    }
    // Cut inside a line, which is not shipped in part.
    Ok(text
        .split_once('\n')
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_default())
}

/// The `*.log` files under `<component>/<date>/`, the most recently modified first.
fn newest_component_logs(component_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut logs: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    let Ok(days) = fs::read_dir(component_dir) else {
        return Vec::new();
    };
    for day in days.filter_map(Result::ok) {
        let day_path = day.path();
        if !day_path.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&day_path) else {
            continue;
        };
        for file in files.filter_map(Result::ok) {
            let path = file.path();
            if path.extension().is_some_and(|ext| ext == "log") {
                let modified = file
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .unwrap_or(std::time::UNIX_EPOCH);
                logs.push((modified, path));
            }
        }
    }
    logs.sort_by(|a, b| b.cmp(a));
    logs.into_iter().map(|(_, path)| path).collect()
}

/// The WARN/ERROR lines of `raw`, newest last, within `budget` bytes.
///
/// The tail rather than the head: a log that has outgrown the budget has done
/// so because the daemon ran for a long time, and the failure being reported
/// happened at the end of it.
fn tail_diagnostic_lines(raw: &str, budget: usize) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut size = 0usize;
    for line in raw.lines().rev() {
        let Some(line) = diagnostic_line(line) else {
            continue;
        };
        size += line.len() + 1;
        if size > budget {
            break;
        }
        kept.push(line);
    }
    kept.reverse();
    if kept.is_empty() {
        return String::new();
    }
    format!(
        "# Only WARN and ERROR lines are included: this log is shared by every chat.\n\
         # Newest last, tail-limited to {budget} bytes.\n{}\n",
        kept.join("\n")
    )
}

/// What the log sweep found, in a sentence a person can act on.
///
/// Pure, so the wording is testable without building a zip.
fn log_summary(sweep: &RequestLogSweep, component_logs: ComponentLogSweep) -> String {
    let mut out = String::from("Log files in this bundle\n========================\n\n");
    if sweep.withheld {
        // Not "0": a zero reads as "this chat made no requests", and the
        // unattributable warning below would blame an older build.
        out.push_str(
            "Request logs (logs/*.jsonl) for this session: withheld, not read. \
             collection-notes.txt says why.\n",
        );
    } else {
        out.push_str(&format!(
            "Request logs (logs/*.jsonl) for this session: {}\n",
            sweep.shipped
        ));
    }
    if sweep.excluded > 0 {
        out.push_str(&format!(
            "Request logs left out because their header names a different session, or \
             names none at all: {}\n",
            sweep.excluded
        ));
        if sweep.shipped == 0 {
            out.push_str(
                "\n  ⚠ Every request log on this machine was unattributable, so NONE of this \n\
                 \x20   session's requests are in this bundle. That is a known shape of an older \n\
                 \x20   build: the header line was only stamped with a session id for scheduled \n\
                 \x20   jobs and sub-agents, never for an ordinary chat turn. The transcript in \n\
                 \x20   session.json is complete and is the better evidence either way.\n",
            );
        }
    }
    out.push_str(&format!(
        "\nComponent logs (logs/cli/, logs/server/): {}\n",
        component_logs.shipped
    ));
    if component_logs.older > 0 {
        out.push_str(&format!(
            "Component logs left out because an earlier version of Biorouter wrote them: {}\n\
             \x20 Such a log can hold what a chat said.\n",
            component_logs.older
        ));
    }
    if component_logs.shipped > 0 {
        out.push_str(
            "  Filtered to WARN and ERROR lines only, newest last. INFO and DEBUG lines are \n\
             \x20 excluded because these logs are shared by every chat on this machine, not just \n\
             \x20 the one being reported.\n\
             \x20 logs/cli/ holds the command line's logs and, as *-acp.log, those of ACP clients.\n",
        );
    }
    let nothing_found =
        sweep.shipped == 0 && sweep.excluded == 0 && component_logs == ComponentLogSweep::default();
    if !sweep.withheld && nothing_found {
        out.push_str("\nNo log files were found on this machine at all.\n");
    }
    out
}

/// The schedules a bundle may hold, once those of private chats are out.
struct SchedulesToShip {
    /// `schedule.json`, byte for byte as it is on disk when nothing was left out.
    list: Vec<u8>,
    /// The schedules in it. A workflow file is named after its schedule's id.
    ids: HashSet<String>,
    left_out: usize,
}

/// Take the schedules private chats made out of `list`, the bytes of
/// `schedule.json`.
///
/// `/loop` and `/schedule` keep the prompt they were given in the schedule's
/// workflow, and a failed run keeps its error on the schedule, so a schedule a
/// private chat made holds that chat's text. [`belongs_to_private_work`] is the
/// scheduler's own answer to where a schedule came from. `shipped_chat` is the
/// chat whose text this bundle holds, and its own schedules stay with it.
///
/// `Err` is a list that does not parse, as a sentence that does not quote it.
async fn schedules_to_ship(
    list: Vec<u8>,
    session_manager: &SessionManager,
    shipped_chat: Option<&str>,
) -> Result<SchedulesToShip, String> {
    let does_not_parse = |error: &serde_json::Error| {
        format!(
            "the list does not parse ({}), so where each schedule came from is not known",
            crate::logging::json_error(error)
        )
    };
    let rows: Vec<serde_json::Value> = if list.trim_ascii().is_empty() {
        Vec::new()
    } else {
        serde_json::from_slice(&list).map_err(|error| does_not_parse(&error))?
    };
    let mut kept = Vec::with_capacity(rows.len());
    let mut ids = HashSet::new();
    let mut left_out = 0;
    for row in rows {
        let job = ScheduledJob::deserialize(&row).map_err(|error| does_not_parse(&error))?;
        let of_the_shipped_chat =
            shipped_chat.is_some() && job.creator_session_id.as_deref() == shipped_chat;
        if of_the_shipped_chat || !belongs_to_private_work(&job, session_manager).await {
            ids.insert(job.id);
            kept.push(row);
        } else {
            left_out += 1;
        }
    }
    let list = if left_out == 0 {
        list
    } else {
        serde_json::to_vec_pretty(&kept).map_err(|error| does_not_parse(&error))?
    };
    Ok(SchedulesToShip {
        list,
        ids,
        left_out,
    })
}

/// `schedule.json` and the workflows its schedules run, each read best-effort.
///
/// `every_schedule` ships what is on disk. Without it the schedules private
/// chats made stay out ([`schedules_to_ship`]), and the note says how many.
async fn push_schedules(
    zip: &mut ZipOut<'_>,
    options: FileOptions,
    sources: &DiagnosticsSources,
    session_manager: &SessionManager,
    every_schedule: bool,
    shipped_chat: Option<&str>,
    notes: &mut Vec<String>,
) -> anyhow::Result<()> {
    let schedule_json = sources.schedule_json();
    let mut list = None;
    if schedule_json.exists() {
        match fs::read(&schedule_json) {
            Ok(bytes) => list = Some(bytes),
            Err(error) => notes.push(format!(
                "schedule.json: could not read {}: {error}",
                schedule_json.display()
            )),
        }
    }

    // `None`: every workflow file ships.
    let mut only: Option<HashSet<String>> = None;
    if !every_schedule {
        let read = list.take();
        let had_a_list = read.is_some();
        match schedules_to_ship(read.unwrap_or_default(), session_manager, shipped_chat).await {
            Ok(schedules) => {
                if schedules.left_out > 0 {
                    notes.push(format!(
                        "schedule.json and scheduled_workflows: {} left out, because a private \
                         chat made them and they hold its text.",
                        schedules.left_out
                    ));
                }
                list = had_a_list.then_some(schedules.list);
                only = Some(schedules.ids);
            }
            Err(why) => {
                notes.push(format!(
                    "schedule.json and scheduled_workflows: left out, because {why}."
                ));
                only = Some(HashSet::new());
            }
        }
    }

    if let Some(bytes) = list {
        zip.start_file("schedule.json", options)?;
        zip.write_all(&bytes)?;
    }
    push_scheduled_workflows(
        zip,
        options,
        &sources.scheduled_workflows_dir(),
        only.as_ref(),
        notes,
    )
}

/// The files under `scheduled_workflows/`, each read best-effort: all of them,
/// or those named after a schedule in `only`.
fn push_scheduled_workflows(
    zip: &mut ZipOut<'_>,
    options: FileOptions,
    scheduled_workflows_dir: &std::path::Path,
    only: Option<&HashSet<String>>,
    notes: &mut Vec<String>,
) -> anyhow::Result<()> {
    if scheduled_workflows_dir.exists() && scheduled_workflows_dir.is_dir() {
        match fs::read_dir(scheduled_workflows_dir) {
            Ok(entries) => {
                for entry in entries.filter_map(|entry| entry.ok()) {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let schedule = path.file_stem().map(|stem| stem.to_string_lossy());
                    if only.is_some_and(|ids| {
                        !schedule.is_some_and(|schedule| ids.contains(schedule.as_ref()))
                    }) {
                        continue;
                    }
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy())
                        .unwrap_or_default();
                    match fs::read(&path) {
                        Ok(bytes) => {
                            zip.start_file(format!("scheduled_workflows/{}", name), options)?;
                            zip.write_all(&bytes)?;
                        }
                        Err(error) => notes.push(format!(
                            "scheduled_workflows/{name}: could not read {}: {error}",
                            path.display()
                        )),
                    }
                }
            }
            Err(error) => notes.push(format!(
                "scheduled_workflows: could not list {}: {error}",
                scheduled_workflows_dir.display()
            )),
        }
    }
    Ok(())
}

/// Where a bundle's files are read from: the request/component logs, the
/// config file and the data dir (`schedule.json`, `scheduled_workflows/`).
///
/// [`generate_diagnostics`] resolves them from [`Paths`] once, first, exactly as
/// it always did. The tests hand in directories of their own instead — see
/// `sources_in` in the tests below for why that is the whole of their
/// isolation.
pub(crate) struct DiagnosticsSources {
    logs_dir: std::path::PathBuf,
    config_path: std::path::PathBuf,
    data_dir: std::path::PathBuf,
}

impl DiagnosticsSources {
    /// The directories a bundle reads on this machine, as `Paths` says now.
    pub(crate) fn resolve() -> Self {
        Self {
            logs_dir: Paths::in_state_dir("logs"),
            config_path: Paths::config_dir().join("config.yaml"),
            data_dir: Paths::data_dir(),
        }
    }

    /// Where the request-log sweep looks — the directory `RequestLog` writes.
    #[cfg(test)]
    pub(crate) fn logs_dir(&self) -> &std::path::Path {
        &self.logs_dir
    }

    /// The config file the bundle redacts and ships — the one
    /// `Config::global()` writes.
    #[cfg(test)]
    pub(crate) fn config_path(&self) -> &std::path::Path {
        &self.config_path
    }

    /// The `schedule.json` the bundle ships — the one the scheduler writes.
    pub(crate) fn schedule_json(&self) -> std::path::PathBuf {
        self.data_dir.join("schedule.json")
    }

    /// The directory whose files the bundle ships as `scheduled_workflows/` —
    /// the one the scheduler copies each job's workflow into.
    pub(crate) fn scheduled_workflows_dir(&self) -> std::path::PathBuf {
        self.data_dir.join("scheduled_workflows")
    }
}

/// The support bundle for one chat, as a zip.
///
/// ⚠ `scope` is the caller's decision about private text, made before this runs
/// ([`DiagnosticsScope`]). The one rule kept in here is Crew's, because it is the
/// same for every caller.
pub async fn generate_diagnostics(
    session_manager: &SessionManager,
    session_id: &str,
    scope: DiagnosticsScope,
) -> anyhow::Result<Vec<u8>> {
    let sources = DiagnosticsSources::resolve();
    generate_diagnostics_from(session_manager, session_id, &scope, &sources).await
}

async fn generate_diagnostics_from(
    session_manager: &SessionManager,
    session_id: &str,
    scope: &DiagnosticsScope,
    sources: &DiagnosticsSources,
) -> anyhow::Result<Vec<u8>> {
    let DiagnosticsSources {
        logs_dir,
        config_path,
        data_dir: _,
    } = sources;

    let system_info = SystemInfo::collect();

    // What is not in the bundle, and why.
    //
    // ⚠ **Every optional source below is best-effort, and that is the whole
    // point of this function.** A diagnostics bundle exists so somebody can
    // report a bug; a collector that refuses to produce one because a single
    // file was unreadable has failed at the one job it has, and it fails
    // hardest in exactly the situation that produces bug reports — a machine
    // where something is already wrong.
    //
    // The concrete case that used to lose: `flush_request_log` rotates
    // `llm_request.{i}.jsonl` → `{i+1}` while this walk holds paths it read
    // from an earlier `read_dir`. A turn running in another window during the
    // report is enough. The read then hits ENOENT, `?` propagated it, the
    // route turned it into a bodyless 500, and the user was told only
    // "Failed to generate diagnostics."
    //
    // So a failure is RECORDED rather than raised, and the notes ship inside
    // the bundle. Silently omitting a file would be worse than failing: the
    // person reading the report needs to know the transcript is missing, not
    // conclude the chat was empty.
    let mut notes: Vec<String> = Vec::new();

    // First, before anything of this chat's own is read. `GET /diagnostics/{id}`
    // and `biorouter session diagnostics` both reach this function, and the
    // transcript is not the only part of a bundle that holds a chat's text: its
    // request logs do too. `export_session` below refuses a Crew chat's
    // transcript on its own, but nothing refused the logs.
    let withheld = why_the_chat_is_left_out(scope, session_id, crew_restricts(session_id).await);
    // DR-15: with the privacy tiers off nothing is private, here as at the
    // export gate.
    let every_schedule =
        *scope == DiagnosticsScope::Everything || !crate::privacy::privacy_tiers_enabled();

    let mut buffer = Vec::new();
    {
        let mut zip = ZipWriter::new(Cursor::new(&mut buffer));
        let options = FileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        let sweep = match &withheld {
            Some(note) => {
                notes.push(note.clone());
                RequestLogSweep {
                    withheld: true,
                    ..RequestLogSweep::default()
                }
            }
            None => push_session_logs(&mut zip, options, logs_dir, session_id, &mut notes)?,
        };
        let component_logs = push_component_logs(&mut zip, options, logs_dir, &mut notes)?;

        // ⚠ Written ALWAYS, and that is the fix. The log sweep used to report
        // nothing at all: `collection-notes.txt` appears only when a file could
        // not be *read*, so a bundle whose every request log was excluded as
        // unattributable looked exactly like a bundle from a machine that had
        // never made a request. The second reading was the natural one and the
        // first was the truth on every desktop turn, because the interactive
        // path did not scope a session id onto the log header.
        //
        // Deliberately NOT folded into `collection-notes.txt`: that file's
        // contract is "a part could not be collected", and its absence is a
        // signal a test pins. "There are no logs on this machine" is not a
        // failure, and an unconditional summary is what makes absence legible
        // without overloading a failure channel.
        zip.start_file("logs-summary.txt", options)?;
        zip.write_all(log_summary(&sweep, component_logs).as_bytes())?;

        // The transcript is the most valuable thing in the bundle and still not
        // worth failing over: logs plus system info are a usable report, and no
        // bundle at all is not. Withheld above is already in the notes, so it
        // is not read at all rather than refused a second time.
        if withheld.is_none() {
            match session_manager.export_session(session_id).await {
                Ok(session_data) => {
                    zip.start_file("session.json", options)?;
                    zip.write_all(session_data.as_bytes())?;
                }
                Err(error) => notes.push(format!(
                    "session.json: could not export session '{session_id}': {error:#}"
                )),
            }
        }

        if config_path.exists() {
            match fs::read(config_path) {
                Ok(raw) => {
                    zip.start_file("config.yaml", options)?;
                    zip.write_all(redact_config_yaml(&String::from_utf8_lossy(&raw)).as_bytes())?;
                }
                Err(error) => notes.push(format!(
                    "config.yaml: could not read {}: {error}",
                    config_path.display()
                )),
            }
        }

        // The row, not the transcript: its provider and model are what the report is about,
        // and they ship even when a Crew grant withholds the chat's content, as usage.txt's
        // per-model rows always have.
        let chat = session_manager.get_session(session_id, false).await.ok();
        zip.start_file("system.txt", options)?;
        zip.write_all(
            system_info
                .to_text(
                    chat.as_ref().and_then(|chat| chat.provider_name.as_deref()),
                    chat.as_ref()
                        .and_then(|chat| chat.model_config.as_ref())
                        .map(|model| model.model_name.as_str()),
                )
                .as_bytes(),
        )?;

        // Token accounting so a usage-mismatch report is self-diagnosing
        // (last-turn vs accumulated vs MTD, per model, incl. cache buckets).
        if let Ok(usage) = UsageDiagnostics::collect(session_manager, session_id).await {
            zip.start_file("usage.txt", options)?;
            zip.write_all(usage.to_text().as_bytes())?;
        }

        push_schedules(
            &mut zip,
            options,
            sources,
            session_manager,
            every_schedule,
            withheld.is_none().then_some(session_id),
            &mut notes,
        )
        .await?;

        // Last, so it can report on everything above it. Absent when nothing
        // is missing, so its presence is itself the signal.
        if !notes.is_empty() {
            zip.start_file("collection-notes.txt", options)?;
            zip.write_all(
                format!(
                    "Some parts of this bundle were left out or could not be collected. The \
                     rest of it is complete and still usable for a bug report.\n\n{}\n",
                    notes.join("\n")
                )
                .as_bytes(),
            )?;
        }

        zip.finish()?;
    }

    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::FORMAT_LINE;
    use crate::session::session_manager::{SessionType, UsageLedgerEntry};
    use tempfile::TempDir;

    /// A bundle's sources inside `temp`, handed to the collector directly.
    ///
    /// ⚠ **No test here may set `BIOROUTER_PATH_ROOT`, and this helper is why
    /// none needs to.** They all used to point it at their `TempDir` under the
    /// env lock and let `generate_diagnostics` resolve `Paths`. The lock orders
    /// the tests that TAKE it; it does nothing about the ones that only read
    /// the variable, and `RequestLog::start` is one: it resolves
    /// `Paths::in_state_dir("logs")` the instant a request starts, and the
    /// provider tests — `providers::versa_azure::routing_tests`,
    /// `bedrock_namespace_tests`, `bedrock`, `knowledge_source_tool`, 70
    /// requests in one whole-lib run (census, 2026-09-21) — open one per
    /// request without the lock. One that starts while a test here holds the
    /// variable writes into that test's logs dir, and its flush renames
    /// `llm_request.{i}` → `{i+1}` under the test's own fixtures. Forced on
    /// the previous shape (a probe opening a `RequestLog` while
    /// `the_bundle_ships_only_the_named_session_s_llm_logs` held its root),
    /// that test failed 10 of 10 with `left: ["logs/llm_request.1.jsonl"]`;
    /// with this helper, 0 of 10. Unforced, whole-lib runs on this branch
    /// failed it as `left: []` and as `left: [".0", ".1"]` (a review counted
    /// 2 of 31). A test whose directory is never the ambient root cannot be
    /// handed anyone's write, whatever the scheduling — which is the property,
    /// rather than a lock that could only ever cover the writers that ask.
    ///
    /// `the_diagnostics_sources_are_never_relocated_through_the_environment`
    /// below holds that line.
    fn sources_in(temp: &TempDir) -> DiagnosticsSources {
        DiagnosticsSources {
            logs_dir: temp.path().join("state").join("logs"),
            config_path: temp.path().join("config").join("config.yaml"),
            data_dir: temp.path().join("data"),
        }
    }

    /// Nothing in this module relocates the process's path root, or reads a
    /// bundle's sources from it. See [`sources_in`] for the measured reason; a
    /// test that goes back to relocating it is exposed to every unlocked
    /// `RequestLog` in the binary again, and fails only when one lands inside
    /// its window.
    ///
    /// The last two needles are the other half. `generate_diagnostics` and
    /// `DiagnosticsSources::resolve` take the sources from `Paths` — in this
    /// binary, the sandbox that every test shares — so a test calling either
    /// bundles whatever logs, `config.yaml` and `schedule.json` its siblings
    /// have written there, and any assertion on the bundle's contents depends
    /// on which of them ran first. The production pairing they stand for is
    /// pinned where each writer lives, under the sandbox pin, instead:
    /// `providers::utils`' `a_request_log_lands_where_the_diagnostics_bundle_reads`,
    /// `config::base`'s `the_config_file_is_the_one_the_diagnostics_bundle_reads`
    /// and `scheduler`'s `the_schedule_lands_where_the_diagnostics_bundle_reads`.
    ///
    /// Over source text because the failure it prevents has no runtime signal
    /// until the race is lost. The needles are assembled so this test's own
    /// text is not a match.
    #[test]
    fn the_diagnostics_sources_are_never_relocated_through_the_environment() {
        let source = include_str!("diagnostics.rs");
        let (_, tests) = source
            .split_once(concat!("#[cfg(test)]\n", "mod tests {"))
            .expect("this file has a tests module");
        let needles = [
            concat!("lock_", "env("),
            concat!("pin_sandbox_", "path_root("),
            concat!("set_", "var("),
            concat!("generate_", "diagnostics("),
            concat!("DiagnosticsSources::", "resolve("),
        ];
        let offenders: Vec<&str> = tests
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .filter(|line| needles.iter().any(|needle| line.contains(needle)))
            .collect();
        assert!(
            offenders.is_empty(),
            "a diagnostics test moves the process-global path root again, or reads a \
             bundle's sources from it:\n  {}\n\
             Unlocked writers follow that variable — every provider test's \
             RequestLog does — so a test holding it on its own TempDir receives \
             their files and their rotation of llm_request.N, and a test that reads \
             through it (generate_diagnostics, DiagnosticsSources::resolve) bundles \
             whatever its siblings wrote into the shared sandbox. Pass the \
             directories with `sources_in(&temp)` to `generate_diagnostics_from` \
             instead.",
            offenders.join("\n  ")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn diagnostics_bundle_succeeds_before_any_logs_exist() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let bundle =
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bundle)).unwrap();

        assert!(archive.by_name("session.json").is_ok());
        assert!(archive.by_name("system.txt").is_ok());
        assert!(archive.by_name("usage.txt").is_ok());
    }

    /// A source that cannot be read must cost that source, not the report.
    ///
    /// This is the whole reason the collector is best-effort. The bundle exists
    /// so somebody can report a bug, and the machine producing one is by
    /// definition a machine where something is already wrong. A collector that
    /// refuses to produce anything because one file was unreadable fails at its
    /// only job, in exactly the situation it was built for.
    ///
    /// The transcript is the strongest case: it is the most valuable thing in
    /// the bundle, and still not worth failing over. A naming a session that
    /// does not exist stands in for every way `export_session` can fail (a
    /// store error, a corrupt row, a session deleted between the reach check
    /// and this call), because they all arrive here as the same `Err`.
    ///
    /// ⚠ The note is the load-bearing half. Silently omitting `session.json`
    /// would be WORSE than failing: whoever reads the report would conclude the
    /// chat was empty rather than that the transcript could not be read.
    #[tokio::test(flavor = "current_thread")]
    async fn an_unreadable_source_costs_that_source_and_not_the_whole_bundle() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));

        let bundle = generate_diagnostics_from(
            &sm,
            "no-such-session-20260820",
            &DiagnosticsScope::TheChat,
            &sources,
        )
        .await
        .expect("an unreadable transcript must not lose the bundle");

        let entries = bundle_entries(bundle);
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();

        assert!(
            names.contains(&"system.txt"),
            "the parts that COULD be collected must still ship: {names:?}"
        );
        assert!(
            !names.contains(&"session.json"),
            "the part that could not be read must be absent rather than empty: {names:?}"
        );

        let notes = entries
            .iter()
            .find(|(name, _)| name == "collection-notes.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .expect("a bundle missing a part must say which part");
        assert!(
            notes.contains("session.json"),
            "the note must name what is missing, or the reader concludes the chat was empty: {notes}"
        );
        assert!(
            notes.contains("no-such-session-20260820"),
            "and name the session it could not export: {notes}"
        );
    }

    /// ⚠ And the notes file must be ABSENT when nothing went wrong, so that its
    /// presence is itself the signal. A notes file on every bundle is one
    /// nobody opens.
    #[tokio::test(flavor = "current_thread")]
    async fn a_clean_collection_ships_no_notes_file() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"session.json"), "{names:?}");
        assert!(
            !names.contains(&"collection-notes.txt"),
            "nothing failed, so nothing should be reported as having failed: {names:?}"
        );
    }

    /// W1-30 (e): `system.txt` names the provider and model the chat itself is bound to, and
    /// labels the machine's configured pair as the default it is. It used to print only the
    /// configured pair under "Provider:", which for a chat on another provider (a Claude Code
    /// chat on a machine configured for Versa) is a different provider from the one the report
    /// is about.
    #[tokio::test(flavor = "current_thread")]
    async fn system_txt_names_the_chats_own_provider() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        sm.update(&session.id)
            .provider_name("claude_code")
            .model_config(crate::model::ModelConfig::new_or_fail(
                "claude-chat-model-w1-30",
            ))
            .apply()
            .await
            .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let system = entries
            .iter()
            .find(|(name, _)| name == "system.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .expect("every bundle carries system.txt");
        assert!(
            system.contains("Chat provider: claude_code\n"),
            "the chat's own provider is missing: {system}"
        );
        assert!(
            system.contains("Chat model: claude-chat-model-w1-30\n"),
            "the chat's own model is missing: {system}"
        );
        assert!(
            system.contains("Configured default provider: "),
            "the configured pair must say it is the default: {system}"
        );
        assert!(
            !system.lines().any(|line| line.starts_with("Provider: ")),
            "an unlabelled provider line reads as the chat's: {system}"
        );
    }

    /// Read every entry of a bundle as `(name, bytes)`.
    fn bundle_entries(bundle: Vec<u8>) -> Vec<(String, Vec<u8>)> {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(Cursor::new(bundle)).unwrap();
        (0..archive.len())
            .map(|i| {
                let mut file = archive.by_index(i).unwrap();
                let name = file.name().to_string();
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).unwrap();
                (name, bytes)
            })
            .collect()
    }

    /// ⚠ The assertion is on the **zip's bytes**, not on the filter's return
    /// value: a correct filter whose result the bundler ignores is the failure
    /// this test exists to catch.
    #[tokio::test(flavor = "current_thread")]
    async fn the_bundle_ships_only_the_named_session_s_llm_logs() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let logs_dir = sources.logs_dir.clone();
        fs::create_dir_all(&logs_dir).unwrap();

        // Three logs on this machine: one from the session being reported, one
        // from somebody else's chat, one from before headers existed.
        fs::write(
            logs_dir.join("llm_request.0.jsonl"),
            format!(
                "{{\"session_id\":\"{}\",\"model_config\":{{}}}}\n{{\"data\":\"MINE\"}}\n",
                session.id
            ),
        )
        .unwrap();
        fs::write(
            logs_dir.join("llm_request.1.jsonl"),
            "{\"session_id\":\"some-other-chat\"}\n{\"data\":\"THEIR PRIVATE PROMPT\"}\n",
        )
        .unwrap();
        fs::write(
            logs_dir.join("llm_request.2.jsonl"),
            "{\"model_config\":{}}\n{\"data\":\"UNATTRIBUTED PROMPT\"}\n",
        )
        .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );

        let log_names: Vec<&str> = entries
            .iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| name.starts_with("logs/"))
            .collect();
        assert_eq!(log_names, vec!["logs/llm_request.0.jsonl"]);

        let all_bytes: Vec<u8> = entries.iter().flat_map(|(_, b)| b.clone()).collect();
        let all = String::from_utf8_lossy(&all_bytes);
        assert!(
            all.contains("MINE"),
            "the reported session's own log is missing"
        );
        assert!(
            !all.contains("THEIR PRIVATE PROMPT"),
            "another chat's transcript is in the bundle"
        );
        assert!(
            !all.contains("UNATTRIBUTED PROMPT"),
            "an unattributable transcript is in the bundle"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_bundled_config_has_its_credentials_redacted() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(temp.path().to_path_buf(), "diag".into(), SessionType::User)
            .await
            .unwrap();

        let config_dir = sources.config_path.parent().unwrap().to_path_buf();
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(
            config_dir.join("config.yaml"),
            "BIOROUTER_PROVIDER: anthropic\n\
             ANTHROPIC_API_KEY: sk-ant-LIVE-CREDENTIAL\n\
             extensions:\n\
             \x20 spoke:\n\
             \x20   name: SPOKEAgent\n\
             \x20   envs:\n\
             \x20     SPOKEAGENT_PASSCODE: hunter2\n\
             \x20     CDW_USERNAME: CAMPUS\\\\jdoe\n",
        )
        .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let (_, config) = entries
            .iter()
            .find(|(name, _)| name == "config.yaml")
            .expect("config.yaml is in the bundle");
        let config = String::from_utf8_lossy(config);

        assert!(!config.contains("sk-ant-LIVE-CREDENTIAL"), "{config}");
        assert!(!config.contains("hunter2"), "{config}");
        assert!(!config.contains("jdoe"), "{config}");
        // Still diagnostic: the shape of the config survives.
        assert!(config.contains("BIOROUTER_PROVIDER: anthropic"), "{config}");
        assert!(config.contains("SPOKEAgent"), "{config}");
    }

    /// The summary distinguishes "there were none" from "there were some and
    /// none of them could be attributed".
    ///
    /// ⚠ These two used to be the SAME bundle: an empty `logs/` directory and a
    /// directory full of `"session_id":null` headers both produced a zip with no
    /// `logs/` entry and no note. The second was the state of every machine
    /// running an ordinary chat, so a reader who took the bundle at face value
    /// concluded the app had made no requests.
    #[test]
    fn the_log_summary_separates_absent_logs_from_unattributable_ones() {
        let none = log_summary(&RequestLogSweep::default(), ComponentLogSweep::default());
        assert!(
            none.contains("No log files were found on this machine at all"),
            "{none}"
        );
        assert!(!none.contains("unattributable"), "{none}");

        let all_excluded = log_summary(
            &RequestLogSweep {
                shipped: 0,
                excluded: 7,
                withheld: false,
            },
            ComponentLogSweep::default(),
        );
        assert!(
            all_excluded.contains("names none at all: 7"),
            "{all_excluded}"
        );
        assert!(
            all_excluded.contains("Every request log on this machine was unattributable"),
            "{all_excluded}"
        );
        assert!(
            !all_excluded.contains("No log files were found on this machine at all"),
            "seven files were found; saying none were is the lie this fixes: {all_excluded}"
        );

        // A withheld sweep read nothing, so it can claim neither a count nor
        // an empty machine.
        let withheld = log_summary(
            &RequestLogSweep {
                withheld: true,
                ..RequestLogSweep::default()
            },
            ComponentLogSweep::default(),
        );
        assert!(withheld.contains("this session: withheld"), "{withheld}");
        assert!(!withheld.contains("this session: 0"), "{withheld}");
        assert!(
            !withheld.contains("No log files were found on this machine at all"),
            "{withheld}"
        );
    }

    /// Fail closed: a Crew registry that cannot be read withholds exactly what
    /// a grant would. "Could not check" is never "no grant".
    #[test]
    fn a_crew_check_that_fails_withholds_the_chat_s_content() {
        let note = crew_withholding("chat-1", Err(anyhow::anyhow!("registry unreadable")))
            .expect("an unreadable Crew registry must withhold the chat's content");
        assert!(note.contains("session.json"), "{note}");
        assert!(note.contains("logs/*.jsonl"), "{note}");
        assert!(note.contains("registry unreadable"), "{note}");

        let granted = crew_withholding("chat-1", Ok(true)).expect("a grant withholds");
        assert!(granted.contains(CREW_EXPORT_REFUSAL), "{granted}");

        assert_eq!(crew_withholding("chat-1", Ok(false)), None);
    }

    /// A chat a Crew grant restricts ships neither its transcript nor its
    /// request logs. The logs here are full request payloads
    /// (`PayloadPolicy::Full`, which no provider writes today), so they carry the
    /// agent-only `<crew_context>` message; the bundle used to refuse only
    /// `session.json` (through `export_session`) and ship the logs beside it,
    /// to the desktop's Diagnostics button and to `biorouter session
    /// diagnostics` alike. The control: a chat no grant restricts still ships
    /// both, so the refusal is Crew's and nothing else's.
    ///
    /// In a process of its own: the Crew registry is process-global.
    #[tokio::test(flavor = "current_thread")]
    async fn a_crew_chat_s_transcript_and_request_logs_stay_out_of_the_bundle() {
        use crate::conversation::message::Message;
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        const CREW_TEXT: &str = "<crew_context>channel says BUDGET-FREEZE-0927</crew_context>";
        const PLAIN_TEXT: &str = "PLAIN-CHAT-PROMPT-0927";

        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let logs_dir = sources.logs_dir.clone();
        fs::create_dir_all(&logs_dir).unwrap();

        let mut chats = Vec::new();
        for (index, text) in [CREW_TEXT, PLAIN_TEXT].into_iter().enumerate() {
            let session = sm
                .create_session(temp.path().to_path_buf(), "chat".into(), SessionType::User)
                .await
                .unwrap();
            sm.add_message(&session.id, &Message::user().with_text(text))
                .await
                .unwrap();
            // The shape `RequestLog` writes under `PayloadPolicy::Full`: the
            // header naming the chat, then the whole request.
            let request = serde_json::json!({
                "data": { "messages": [ { "role": "user", "content": text } ] }
            });
            fs::write(
                logs_dir.join(format!("llm_request.{index}.jsonl")),
                format!(
                    "{}\n{request}\n",
                    serde_json::json!({ "session_id": session.id, "model_config": {} })
                ),
            )
            .unwrap();
            chats.push(session.id);
        }
        let (crew, plain) = (&chats[0], &chats[1]);
        let _grant = crate::crew::install_test_scope(crew, None).await;

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, crew, &DiagnosticsScope::Everything, &sources)
                .await
                .expect("a Crew chat still gets a bundle, without its own content"),
        );
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(
            !names.iter().any(|name| name.starts_with("logs/")),
            "a Crew chat's request logs are in the bundle: {names:?}"
        );
        assert!(
            !names.contains(&"session.json"),
            "a Crew chat's transcript is in the bundle: {names:?}"
        );
        assert!(
            names.contains(&"system.txt"),
            "the rest of the bundle still ships: {names:?}"
        );
        let all_bytes: Vec<u8> = entries.iter().flat_map(|(_, b)| b.clone()).collect();
        let all = String::from_utf8_lossy(&all_bytes);
        assert!(
            !all.contains("BUDGET-FREEZE-0927"),
            "channel text reached the bundle"
        );
        let notes = entries
            .iter()
            .find(|(name, _)| name == "collection-notes.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .expect("a bundle missing the transcript must say why");
        assert!(notes.contains("Crew grant"), "{notes}");
        assert!(notes.contains(CREW_EXPORT_REFUSAL), "{notes}");
        let summary = entries
            .iter()
            .find(|(name, _)| name == "logs-summary.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .expect("every bundle carries a log summary");
        assert!(summary.contains("this session: withheld"), "{summary}");

        // Control: a chat no grant restricts ships its transcript and its log.
        let entries = bundle_entries(
            generate_diagnostics_from(&sm, plain, &DiagnosticsScope::Everything, &sources)
                .await
                .unwrap(),
        );
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"session.json"), "{names:?}");
        assert_eq!(
            names
                .iter()
                .filter(|name| name.starts_with("logs/"))
                .collect::<Vec<_>>(),
            vec![&"logs/llm_request.1.jsonl"]
        );
        let all_bytes: Vec<u8> = entries.iter().flat_map(|(_, b)| b.clone()).collect();
        let all = String::from_utf8_lossy(&all_bytes);
        assert!(
            all.contains(PLAIN_TEXT),
            "the plain chat's content is missing"
        );
        assert!(
            !all.contains("BUDGET-FREEZE-0927"),
            "another chat's channel text reached the plain chat's bundle"
        );
    }

    /// Two private chats and a public one, each with a request log, a `/loop` it made and that
    /// loop's last error. Every text names its chat, so a bundle can be searched for it. The
    /// fourth schedule is a workflow the person scheduled, which no chat made.
    async fn chats_with_schedules(temp: &TempDir, sources: &DiagnosticsSources) -> SessionManager {
        use crate::conversation::message::Message;
        use crate::privacy::SessionClassification;

        let sm = SessionManager::new(temp.path().join("sessions"));
        let workflows = sources.scheduled_workflows_dir();
        fs::create_dir_all(&workflows).unwrap();
        fs::create_dir_all(&sources.logs_dir).unwrap();

        let mut jobs = Vec::new();
        for (at, name) in ["first-private", "other-private", "public"]
            .into_iter()
            .enumerate()
        {
            let chat = sm
                .create_session(temp.path().to_path_buf(), name.into(), SessionType::User)
                .await
                .unwrap();
            sm.add_message(
                &chat.id,
                &Message::user().with_text(format!("{name}: said in the chat")),
            )
            .await
            .unwrap();
            if name != "public" {
                sm.update(&chat.id)
                    .raise_privacy(SessionClassification::Private, "turn:versa_azure")
                    .apply()
                    .await
                    .unwrap();
            }
            fs::write(
                sources.logs_dir.join(format!("llm_request.{at}.jsonl")),
                format!(
                    "{}\n{{\"data\":\"{name}: sent to the model\"}}\n",
                    serde_json::json!({ "session_id": chat.id, "model_config": {} })
                ),
            )
            .unwrap();
            jobs.push((format!("loop-{name}"), name, Some(chat.id)));
        }
        jobs.push(("weekly".to_string(), "workflow", None));

        let list: Vec<serde_json::Value> = jobs
            .into_iter()
            .map(|(id, name, creator)| {
                let file = workflows.join(format!("{id}.yaml"));
                fs::write(&file, format!("prompt: '{name}: asked every day'\n")).unwrap();
                serde_json::json!({
                    "id": id,
                    "source": file,
                    "cron": "0 0 9 * * *",
                    "last_run": null,
                    "creator_session_id": creator,
                    "last_error": format!("{name}: the last run failed"),
                    "a_later_field": 1,
                })
            })
            .collect();
        fs::write(sources.schedule_json(), serde_json::to_vec(&list).unwrap()).unwrap();
        sm
    }

    async fn chat_named(sm: &SessionManager, name: &str) -> String {
        sm.list_sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|chat| chat.name == name)
            .expect("the fixture made this chat")
            .id
    }

    fn holds(entries: &[(String, Vec<u8>)], text: &str) -> Vec<String> {
        entries
            .iter()
            .filter(|(_, bytes)| String::from_utf8_lossy(bytes).contains(text))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// A report without the chat has none of its text in any file: not the transcript, not the
    /// request logs and not a schedule it made. The rest still ships, and the notes give the
    /// caller's sentence.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bundle_without_the_chat_holds_none_of_its_text() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = chats_with_schedules(&temp, &sources).await;
        let id = chat_named(&sm, "first-private").await;

        let why = "The chat was left out because of a test.";
        let scope = DiagnosticsScope::WithoutTheChat(why.to_string());
        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &id, &scope, &sources)
                .await
                .unwrap(),
        );

        assert_eq!(holds(&entries, "first-private"), Vec::<String>::new());
        assert_eq!(holds(&entries, "other-private"), Vec::<String>::new());
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        for shipped in [
            "system.txt",
            "usage.txt",
            "logs-summary.txt",
            "schedule.json",
            "scheduled_workflows/loop-public.yaml",
            "scheduled_workflows/weekly.yaml",
        ] {
            assert!(names.contains(&shipped), "{shipped}: {names:?}");
        }
        assert_eq!(holds(&entries, why), ["collection-notes.txt"]);
        assert_eq!(
            holds(&entries, "scheduled_workflows: 2 left out"),
            ["collection-notes.txt"]
        );
        assert_eq!(
            holds(&entries, "this session: withheld"),
            ["logs-summary.txt"]
        );
    }

    /// The report about one chat has that chat's schedules and those of public work. A schedule
    /// another private chat made is that chat's text, so it stays out, whichever chat the report
    /// is about. What is left of the list is as it was, fields this version does not know included.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bundle_about_one_chat_leaves_out_what_other_private_chats_scheduled() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = chats_with_schedules(&temp, &sources).await;

        for (about, ships, stays_out) in [
            (
                "public",
                vec!["loop-public", "weekly"],
                vec!["first-private", "other-private"],
            ),
            (
                "first-private",
                vec!["loop-first-private", "loop-public", "weekly"],
                vec!["other-private"],
            ),
        ] {
            let id = chat_named(&sm, about).await;
            let entries = bundle_entries(
                generate_diagnostics_from(&sm, &id, &DiagnosticsScope::TheChat, &sources)
                    .await
                    .unwrap(),
            );
            assert_eq!(
                holds(&entries, &format!("{about}: said in the chat")),
                ["session.json"]
            );
            for chat in stays_out {
                assert_eq!(holds(&entries, chat), Vec::<String>::new(), "{about}");
            }
            let list = entries
                .iter()
                .find(|(name, _)| name == "schedule.json")
                .map(|(_, bytes)| serde_json::from_slice::<serde_json::Value>(bytes).unwrap())
                .expect("the list still ships");
            let ids: Vec<&str> = list
                .as_array()
                .unwrap()
                .iter()
                .map(|job| {
                    assert_eq!(job["a_later_field"], 1);
                    job["id"].as_str().unwrap()
                })
                .collect();
            assert_eq!(ids, ships, "{about}");
            for id in ships {
                assert_eq!(
                    holds(&entries, "asked every day")
                        .iter()
                        .filter(|name| **name == format!("scheduled_workflows/{id}.yaml"))
                        .count(),
                    1,
                    "{about}: {id}"
                );
            }
        }
    }

    /// The person at the desktop app gets every schedule, with the list byte for byte as it is.
    #[tokio::test(flavor = "current_thread")]
    async fn a_whole_bundle_ships_every_schedule_as_it_is() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = chats_with_schedules(&temp, &sources).await;
        let id = chat_named(&sm, "first-private").await;

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &id, &DiagnosticsScope::Everything, &sources)
                .await
                .unwrap(),
        );
        let list = entries
            .iter()
            .find(|(name, _)| name == "schedule.json")
            .map(|(_, bytes)| bytes.clone())
            .unwrap();
        assert_eq!(list, fs::read(sources.schedule_json()).unwrap());
        assert_eq!(holds(&entries, "asked every day").len(), 4);
        assert!(!entries
            .iter()
            .any(|(name, _)| name == "collection-notes.txt"));
    }

    /// A list that does not parse cannot say which chat made what, so none of it ships, and the
    /// note does not quote it.
    #[tokio::test(flavor = "current_thread")]
    async fn a_schedule_list_that_does_not_parse_is_left_out() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = chats_with_schedules(&temp, &sources).await;
        let id = chat_named(&sm, "public").await;
        fs::write(sources.schedule_json(), "[{\"id\": \"first-private\", ").unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        assert_eq!(holds(&entries, "first-private"), Vec::<String>::new());
        assert_eq!(holds(&entries, "asked every day"), Vec::<String>::new());
        assert!(!entries.iter().any(|(name, _)| name == "schedule.json"));
        assert_eq!(
            holds(&entries, "the list does not parse"),
            ["collection-notes.txt"]
        );
    }

    /// Crew's reason is the one a reader gets, because it holds whatever the caller had to say.
    #[test]
    fn a_crew_grant_answers_before_the_callers_reason() {
        let scope = DiagnosticsScope::WithoutTheChat("the caller's reason".to_string());
        let crew = why_the_chat_is_left_out(&scope, "chat-1", Ok(true)).unwrap();
        assert!(crew.contains(CREW_EXPORT_REFUSAL), "{crew}");
        assert!(!crew.contains("the caller's reason"), "{crew}");

        let callers = why_the_chat_is_left_out(&scope, "chat-1", Ok(false)).unwrap();
        assert!(callers.contains("session.json"), "{callers}");
        assert!(callers.ends_with("the caller's reason"), "{callers}");

        for whole in [DiagnosticsScope::Everything, DiagnosticsScope::TheChat] {
            assert!(why_the_chat_is_left_out(&whole, "chat-1", Ok(true)).is_some());
            assert_eq!(why_the_chat_is_left_out(&whole, "chat-1", Ok(false)), None);
        }
    }

    /// Only WARN and ERROR survive the component-log filter.
    ///
    /// The level test is what stands in for `log_belongs_to_session` on a log
    /// that names no session: INFO and DEBUG are where another chat's content
    /// is, so a filter that let them through would re-open the defect the
    /// request-log attribution rule closed.
    #[test]
    fn component_logs_keep_only_diagnostic_levels() {
        let raw = concat!(
            "2026-09-05T17:34:53.579160Z  INFO biorouterd::x: listening on 127.0.0.1:1\n",
            "2026-09-05T17:34:54.000000Z DEBUG biorouter::y: prompt fragment from another chat\n",
            "2026-09-05T17:34:55.000000Z  WARN biorouter::z: extension failed to load\n",
            "2026-09-05T17:34:56.000000Z ERROR biorouter::w: provider returned 429\n",
            "2026-09-05T17:34:57.000000Z TRACE biorouter::v: noise\n",
        );
        let filtered = tail_diagnostic_lines(raw, 64 * 1024);
        assert!(filtered.contains("extension failed to load"), "{filtered}");
        assert!(filtered.contains("provider returned 429"), "{filtered}");
        assert!(!filtered.contains("listening on"), "{filtered}");
        assert!(
            !filtered.contains("prompt fragment from another chat"),
            "a DEBUG line carries other sessions' content: {filtered}"
        );
        assert!(!filtered.contains("noise"), "{filtered}");
        // Order is preserved, newest last, so a reader scans down to the failure.
        let warn = filtered.find("extension failed").unwrap();
        let error = filtered.find("provider returned").unwrap();
        assert!(warn < error, "{filtered}");
    }

    /// A log with nothing but INFO produces no entry rather than an empty file.
    #[test]
    fn a_component_log_with_no_warnings_ships_nothing() {
        let raw = "2026-09-05T17:34:53.579160Z  INFO biorouterd::x: fine\n";
        assert!(tail_diagnostic_lines(raw, 1024).is_empty());
        assert!(tail_diagnostic_lines("", 1024).is_empty());
        // A line the parser cannot place is not silently promoted.
        assert!(tail_diagnostic_lines("panicked at 'boom'\n", 1024).is_empty());
    }

    /// The tail is kept, not the head: a long-running daemon's failure is at
    /// the end of its log.
    #[test]
    fn the_component_log_tail_is_what_survives_the_budget() {
        let mut raw = String::new();
        for i in 0..500 {
            raw.push_str(&format!(
                "2026-09-05T17:34:53.579160Z ERROR biorouter::x: failure number {i}\n"
            ));
        }
        let filtered = tail_diagnostic_lines(&raw, 512);
        assert!(filtered.contains("failure number 499"), "{filtered}");
        assert!(!filtered.contains("failure number 0\n"), "{filtered}");
        assert!(filtered.len() < 1024, "{}", filtered.len());
    }

    /// The command line and ACP write JSON, one object a line. Their warnings ship in the shape of
    /// the daemon's, and what the line was written inside does not ship.
    #[test]
    fn a_json_log_keeps_its_warnings_and_not_its_spans() {
        let raw = concat!(
            r#"{"timestamp":"2026-12-21T17:34:53.579160Z","level":"DEBUG","fields":{"message":"a \"WARN\" in the text"},"target":"biorouter::a"}"#,
            "\n",
            r#"{"timestamp":"2026-12-21T17:34:54.000000Z","level":"WARN","fields":{"message":"first line\nsecond line","attempt":2,"extension":"files"},"target":"biorouter::b","span":{"session":"what the chat said","name":"reply"},"spans":[{"session":"what the chat said","name":"reply"}]}"#,
            "\n",
            r#"{"timestamp":"2026-12-21T17:34:55.000000Z","level":"ERROR","fields":{"message":"the provider returned 429"},"target":"biorouter_acp::server"}"#,
            "\n",
            r#"{"timestamp":"2026-12-21T17:34:56.000000Z","level":"WARN","fields":{"message":"response error","error":"what a tool said"},"target":"rmcp::service"}"#,
            "\n",
            "{\"level\":\"WARN\", cut off\n",
        );
        let filtered = tail_diagnostic_lines(raw, 64 * 1024);
        let lines: Vec<&str> = filtered.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            lines,
            [
                "2026-12-21T17:34:54.000000Z  WARN biorouter::b: first line\\nsecond line \
                 attempt=2 extension=\"files\"",
                "2026-12-21T17:34:55.000000Z ERROR biorouter_acp::server: the provider returned 429",
            ]
        );
    }

    /// The daemon's text puts the spans before the target, with the arguments they were opened
    /// with. Only what comes after them ships.
    #[test]
    fn a_text_log_keeps_its_warnings_and_not_its_spans() {
        for (line, kept) in [
            (
                "2026-12-21T17:34:53.579160Z  WARN reply{said=\"a: b}: c\"}:call{id=1}: \
                 biorouter::x: the tool is gone",
                "2026-12-21T17:34:53.579160Z  WARN biorouter::x: the tool is gone",
            ),
            (
                "2026-12-21T17:34:53.579160Z ERROR biorouter::x: bad answer {\"code\": 5}",
                "2026-12-21T17:34:53.579160Z ERROR biorouter::x: bad answer {\"code\": 5}",
            ),
            // A span whose value runs over the end of the line.
            (
                "2026-12-21T17:34:53.579160Z  WARN reply{said=the first line",
                "2026-12-21T17:34:53.579160Z  WARN (not shown)",
            ),
        ] {
            assert_eq!(diagnostic_line(line).as_deref(), Some(kept));
        }
        let quoted = "2026-12-21T17:34:53.579160Z  WARN call{id=1}: rmcp::service: response error \
                      error=ErrorData { message: \"what a tool said\" }";
        assert_eq!(diagnostic_line(quoted), None);
    }

    /// The end of a large log is read, and the line the cut falls in is dropped.
    #[test]
    fn only_the_end_of_a_large_log_is_read() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("a.log");
        fs::write(&path, "first line\nsecond line\nthird line\n").unwrap();
        assert_eq!(read_tail(&path, 1024).unwrap().lines().count(), 3);
        assert_eq!(read_tail(&path, 16).unwrap(), "third line\n");
    }

    /// Every command and every ACP client writes a log of its own, and the newest is often the
    /// command that makes the bundle. The warnings are in one of the others.
    #[tokio::test(flavor = "current_thread")]
    async fn the_warnings_of_an_acp_log_reach_the_bundle() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let day = sources.logs_dir.clone().join("cli").join("2026-12-21");
        fs::create_dir_all(&day).unwrap();
        let line = |level: &str, message: &str| {
            format!(
                "{{\"timestamp\":\"2026-12-21T09:00:00.000000Z\",\"level\":\"{level}\",\
                 \"fields\":{{\"message\":\"{message}\"}},\"target\":\"biorouter::x\"}}\n"
            )
        };
        let now = std::time::SystemTime::now();
        let log = |lines: String| format!("{FORMAT_LINE}{lines}");
        for (age, name, text) in [
            (
                300,
                "20261221_085500-acp.log",
                log(line("WARN", "the server went away")),
            ),
            (
                200,
                "20261221_085600.log",
                log(line("ERROR", "no such model")),
            ),
            (
                100,
                "20261221_085700.log",
                log(line("DEBUG", "nothing to report")),
            ),
            (0, "20261221_090000.log", log(String::new())),
        ] {
            fs::write(day.join(name), text).unwrap();
            fs::File::options()
                .write(true)
                .open(day.join(name))
                .unwrap()
                .set_modified(now - std::time::Duration::from_secs(age))
                .unwrap();
        }

        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let text = |name: &str| {
            entries
                .iter()
                .find(|(entry, _)| entry == name)
                .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_else(|| panic!("{name} is not in the bundle"))
        };
        assert!(text("logs/cli/20261221_085500-acp.log").contains("the server went away"));
        assert!(text("logs/cli/20261221_085600.log").contains("no such model"));
        let logs = entries
            .iter()
            .filter(|(name, _)| name.starts_with("logs/cli/"))
            .count();
        assert_eq!(logs, 2, "a log with nothing to say is not shipped");
        let summary = text("logs-summary.txt");
        assert!(summary.contains("logs/server/): 2"), "{summary}");
        assert!(!summary.contains("an earlier version"), "{summary}");
    }

    /// A log an earlier version wrote can hold what a chat said on a warning too, so none of it
    /// ships, whichever program wrote it, and the summary says that it was left out.
    #[tokio::test(flavor = "current_thread")]
    async fn a_log_from_an_earlier_version_stays_out_of_the_bundle() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        for (component, name, line) in [
            (
                "cli",
                "20261201_085500-acp.log",
                r#"{"timestamp":"2026-12-01T08:55:00.000000Z","level":"WARN","fields":{"message":"Skipping malformed extension config entry","value":"zebraword"},"target":"biorouter::config::extensions"}"#,
            ),
            (
                "server",
                "20261201_085600-biorouterd.log",
                "2026-12-01T08:56:00.000000Z  WARN biorouter::agents::retry: Success check \
                 failed: zebraword",
            ),
        ] {
            let day = sources.logs_dir.join(component).join("2026-12-01");
            fs::create_dir_all(&day).unwrap();
            fs::write(day.join(name), format!("{line}\n")).unwrap();
        }

        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        for (name, bytes) in &entries {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains("zebraword"), "{name}: {text}");
            assert!(!name.starts_with("logs/"), "{name} was shipped");
        }
        let summary = entries
            .iter()
            .find(|(name, _)| name == "logs-summary.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .unwrap();
        assert!(
            summary.contains("left out because an earlier version of Biorouter wrote them: 2"),
            "{summary}"
        );
        assert!(!summary.contains("No log files were found"), "{summary}");
    }

    /// Every bundle carries the summary, whatever the sweep found.
    #[tokio::test(flavor = "current_thread")]
    async fn every_bundle_carries_a_log_summary() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let summary = entries
            .iter()
            .find(|(name, _)| name == "logs-summary.txt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .expect("every bundle explains what its log sweep found");
        assert!(summary.contains("Request logs"), "{summary}");
    }

    /// The daemon's own log reaches the bundle at all.
    ///
    /// ⚠ It never did: the sweep walked the ROOT of `logs/` for `*.jsonl`, so
    /// `logs/server/<date>/*.log` was not a candidate under any circumstances.
    #[tokio::test(flavor = "current_thread")]
    async fn the_daemon_s_own_warnings_reach_the_bundle() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let day = sources.logs_dir.clone().join("server").join("2026-09-05");
        fs::create_dir_all(&day).unwrap();
        fs::write(
            day.join("20260905_103453-biorouterd.log"),
            format!(
                "{FORMAT_LINE}\
                 2026-09-05T17:34:53.579160Z  INFO biorouterd::x: listening\n\
                 2026-09-05T17:34:55.000000Z ERROR biorouter::z: the extension did not load\n"
            ),
        )
        .unwrap();

        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let entries = bundle_entries(
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap(),
        );
        let (name, bytes) = entries
            .iter()
            .find(|(name, _)| name.starts_with("logs/server/"))
            .expect("the daemon's own log is in the bundle");
        let text = String::from_utf8_lossy(bytes);
        assert!(name.ends_with("-biorouterd.log"), "{name}");
        assert!(text.contains("the extension did not load"), "{text}");
        assert!(!text.contains("listening"), "INFO must not ship: {text}");
    }

    #[test]
    fn an_unattributable_log_is_not_this_session_s() {
        assert!(log_belongs_to_session(
            "{\"session_id\":\"abc\"}\n{\"data\":1}",
            "abc"
        ));
        assert!(!log_belongs_to_session("{\"session_id\":\"abc\"}\n", "def"));
        assert!(!log_belongs_to_session("{\"session_id\":null}\n", "abc"));
        assert!(!log_belongs_to_session("{\"model_config\":{}}\n", "abc"));
        assert!(!log_belongs_to_session("not json at all\n", "abc"));
        assert!(!log_belongs_to_session("", "abc"));
    }

    #[test]
    fn redaction_covers_credential_keys_and_every_extension_env() {
        let out = redact_config_yaml(
            "OPENAI_API_KEY: sk-live\n\
             GITHUB_TOKEN: ghp_live\n\
             harmless: keep-me\n\
             extensions:\n\
             \x20 a:\n\
             \x20   envs:\n\
             \x20     ANY_NAME_AT_ALL: value\n",
        );
        assert!(!out.contains("sk-live"), "{out}");
        assert!(!out.contains("ghp_live"), "{out}");
        assert!(!out.contains("value"), "{out}");
        assert!(out.contains("keep-me"), "{out}");
    }

    #[test]
    fn unparseable_config_is_replaced_rather_than_shipped() {
        // A tab in the indentation: YAML forbids it, so this cannot parse.
        let out = redact_config_yaml("root:\n\tANTHROPIC_API_KEY: sk-live\n");
        assert!(!out.contains("sk-live"), "{out}");
        assert!(out.starts_with('#'), "{out}");
    }

    #[tokio::test]
    async fn usage_diagnostics_records_cache_and_distinguishes_last_turn_from_accumulated() {
        let temp = TempDir::new().unwrap();
        let sm = SessionManager::new(temp.path().to_path_buf());
        let session = sm
            .create_session(temp.path().to_path_buf(), "diag".into(), SessionType::User)
            .await
            .unwrap();

        sm.apply_usage_event(UsageLedgerEntry {
            event_key: "diagnostics-provider-call-1".to_string(),
            session_id: session.id.clone(),
            schedule_id: None,
            current_total_tokens: Some(740),
            current_input_tokens: Some(100),
            current_output_tokens: Some(40),
            billed_total_tokens: Some(740),
            input_tokens: Some(100),
            output_tokens: Some(40),
            model_id: Some("claude-sonnet-4-20250514".to_string()),
            provider: Some("anthropic".to_string()),
            cache_read_tokens: Some(500),
            cache_creation_tokens: Some(100),
        })
        .await
        .unwrap();
        sm.apply_usage_event(UsageLedgerEntry {
            event_key: "diagnostics-provider-call-2".to_string(),
            session_id: session.id.clone(),
            schedule_id: None,
            current_total_tokens: Some(215),
            current_input_tokens: Some(10),
            current_output_tokens: Some(5),
            billed_total_tokens: Some(215),
            input_tokens: Some(10),
            output_tokens: Some(5),
            model_id: Some("claude-sonnet-4-20250514".to_string()),
            provider: Some("anthropic".to_string()),
            cache_read_tokens: Some(200),
            cache_creation_tokens: Some(0),
        })
        .await
        .unwrap();

        let diag = UsageDiagnostics::collect(&sm, &session.id).await.unwrap();
        assert_eq!(diag.last_turn_total_tokens, Some(215));
        assert_eq!(diag.last_turn_input_tokens, Some(10));
        assert_eq!(diag.last_turn_output_tokens, Some(5));
        assert_eq!(diag.accumulated_total_tokens, Some(955));
        assert_eq!(diag.accumulated_input_tokens, Some(110));
        assert_eq!(diag.accumulated_output_tokens, Some(45));
        // Session cache totals sum across turns: read 500+200=700, creation 100.
        assert_eq!(diag.session_cache_read_tokens, Some(700));
        assert_eq!(diag.session_cache_creation_tokens, Some(100));
        assert_eq!(diag.per_model.len(), 1);
        assert_eq!(diag.per_model[0].cache_read_tokens, Some(700));
        assert_eq!(diag.per_model[0].turns, 2);
        // MTD picks up both turns; priced because Claude is on the pricing card.
        assert!(diag.month_to_date.cost.is_some());
        assert_eq!(diag.month_to_date.cache_read_tokens, Some(700));

        let text = diag.to_text();
        assert!(text.contains("Last turn"));
        assert!(text.contains("Accumulated session counters"));
        assert!(text.contains("cache_read=700"));
        assert!(text.contains("Month-to-date"));
    }

    #[tokio::test]
    async fn usage_diagnostics_prints_the_session_cost_with_the_long_context_tier() {
        let temp = TempDir::new().unwrap();
        let sm = SessionManager::new(temp.path().to_path_buf());
        let session = sm
            .create_session(temp.path().to_path_buf(), "diag".into(), SessionType::User)
            .await
            .unwrap();
        // One Sol request over 272k and one under it.
        for (key, input, cached) in [("long", 200_000, 100_000), ("short", 100_000, 0)] {
            sm.apply_usage_event(UsageLedgerEntry {
                event_key: key.to_string(),
                session_id: session.id.clone(),
                schedule_id: None,
                current_total_tokens: Some(input + cached + 1_000),
                current_input_tokens: Some(input),
                current_output_tokens: Some(1_000),
                billed_total_tokens: Some(i64::from(input + cached + 1_000)),
                input_tokens: Some(input),
                output_tokens: Some(1_000),
                model_id: Some("gpt-5.6-sol-2026-07-09".to_string()),
                provider: Some("versa_azure".to_string()),
                cache_read_tokens: Some(cached),
                cache_creation_tokens: Some(0),
            })
            .await
            .unwrap();
        }

        let diag = UsageDiagnostics::collect(&sm, &session.id).await.unwrap();
        let row = &diag.per_model[0];
        // Long: 200k x $8 + 100k x $0.80 + 1k x $30; short: 100k x $4 + 1k x $20.
        let want = (200_000.0 * 8.0
            + 100_000.0 * 0.80
            + 1_000.0 * 30.0
            + 100_000.0 * 4.0
            + 1_000.0 * 20.0)
            / 1e6;
        assert!((row.cost.unwrap() - want).abs() < 1e-9, "{:?}", row.cost);
        assert!(!row.cost_is_partial);
        assert_eq!(row.long_context_turns, 1);

        let text = diag.to_text();
        assert!(
            text.contains(&format!("Session cost: ${want:.4}")),
            "{text}"
        );
        assert!(
            text.contains("long-context tier applied to 1 request(s)"),
            "{text}"
        );
        assert!(text.contains("(1 at the long-context rate)"), "{text}");
    }

    /// P-18: a diagnostics bundle never carries the dictation history. The history sits
    /// in the local data folder, which on macOS and Linux is the data folder the bundle
    /// reads `schedule.json` from, so the sentinel is planted there, beside a schedule the
    /// bundle does ship.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bundle_never_holds_the_dictation_history() {
        let temp = TempDir::new().unwrap();
        let sources = sources_in(&temp);
        let sentinel = "HISTORY-SENTINEL-EPAS1-20261126";
        let history = temp.path().join("data").join("dictation").join("history");
        fs::create_dir_all(&history).unwrap();
        fs::write(
            history.join("history.jsonl"),
            format!(
                "{{\"format\":\"biorouter.dictation.history\",\"version\":1}}\n{{\"text\":\"{sentinel}\"}}\n"
            ),
        )
        .unwrap();
        fs::write(history.join("settings.json"), sentinel).unwrap();
        fs::write(temp.path().join("data").join("schedule.json"), "[]").unwrap();
        let sm = SessionManager::new(temp.path().join("sessions"));
        let session = sm
            .create_session(
                temp.path().to_path_buf(),
                "diagnostics".into(),
                SessionType::User,
            )
            .await
            .unwrap();

        let bundle =
            generate_diagnostics_from(&sm, &session.id, &DiagnosticsScope::TheChat, &sources)
                .await
                .unwrap();
        let entries = bundle_entries(bundle);
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert!(
            names.contains(&"schedule.json"),
            "the data folder is read: {names:?}"
        );
        for (name, bytes) in &entries {
            assert!(
                !name.contains("dictation") && !name.contains("history.jsonl"),
                "the bundle holds {name}"
            );
            assert!(
                !String::from_utf8_lossy(bytes).contains(sentinel),
                "{name} holds dictation history text"
            );
        }
    }
}
