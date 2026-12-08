//! `biorouter session decisions <SESSION_ID>`: every decision-model call one
//! chat made, aggregated first and then paged.
//!
//! Decision calls can number in the thousands in one chat (a monitor every
//! iteration, a `decide` batch over hundreds of chunks), so the output leads
//! with the aggregates every surface draws: one line per source and criterion,
//! then one line per source per recent turn. Individual calls follow as a page,
//! newest first, with filters and a cursor for the next page. This is the
//! terminal counterpart of the desktop's decision history view, which is the
//! only other place individual calls are listed.
//!
//! The data comes from the same functions every surface reads,
//! `biorouter::decision::log::{summary, list}`:
//!
//! * **With a reachable daemon** this asks `GET /sessions/{id}/decisions/summary`
//!   and `GET /sessions/{id}/decisions`, which apply the daemon's reach gate.
//! * **With none** it runs the same functions against the local session store,
//!   under the same tier rule the route applies, so unsetting the secret is not
//!   a way around the daemon's gate: a terminal on a public model is refused a
//!   private chat.

use anyhow::{anyhow, bail, Result};
use biorouter::decision::log::{
    DecisionAggregate, DecisionPage, DecisionQuery, DecisionRecord, DecisionTurnMarkerItem,
    DecisionTurnSummary, SessionDecisionSummary, MAX_PAGE,
};
use biorouter::decision::{DecisionOrigin, DecisionOutcome, Question};
use biorouter::privacy::visibility::may_read;
use biorouter::privacy::ProviderTier;
use biorouter::session::SessionManager;
use chrono::{DateTime, Local, Utc};

use super::apps::{configured_port, daemon_ok, DAEMON_HOST};
use super::decide::{clip, format_latency, format_p, origin_word, probability_bar, short_model};
use super::session_watch::{
    daemon_auth, daemon_get_json, no_daemon_at, refusal_sentence, with_supplied_key, DaemonAuth,
};

/// How long one request to the daemon may take.
const REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
/// The page size when `--limit` is not given.
pub const DEFAULT_LIMIT: u32 = 20;
/// Cells of the short bar beside each line.
const SHORT_BAR: usize = 8;

/// What a terminal on a public model is told about a private chat on the local
/// path. The daemon's own refusal is printed as the daemon wrote it.
pub const LOCAL_OUT_OF_REACH: &str =
    "This chat is private, and this terminal is configured for a model hosted outside your \
     institution, so its decisions are not shown here. Run this from a terminal configured for a \
     private model, or open the chat in the desktop app.";

/// `--source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SourceArg {
    Monitor,
    Tool,
    Gate,
    Chat,
    Adhoc,
}

impl From<SourceArg> for DecisionOrigin {
    fn from(source: SourceArg) -> Self {
        match source {
            SourceArg::Monitor => DecisionOrigin::Monitor,
            SourceArg::Tool => DecisionOrigin::Tool,
            SourceArg::Gate => DecisionOrigin::Gate,
            SourceArg::Chat => DecisionOrigin::Chat,
            SourceArg::Adhoc => DecisionOrigin::Adhoc,
        }
    }
}

/// `--outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OutcomeArg {
    Passed,
    Failed,
    Decided,
    Error,
    Refused,
}

impl From<OutcomeArg> for DecisionOutcome {
    fn from(outcome: OutcomeArg) -> Self {
        match outcome {
            OutcomeArg::Passed => DecisionOutcome::Passed,
            OutcomeArg::Failed => DecisionOutcome::Failed,
            OutcomeArg::Decided => DecisionOutcome::Decided,
            OutcomeArg::Error => DecisionOutcome::Error,
            OutcomeArg::Refused => DecisionOutcome::Refused,
        }
    }
}

/// The filters `session decisions` takes.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct DecisionFilters {
    /// Only calls from this source.
    #[arg(long, value_enum)]
    pub source: Option<SourceArg>,
    /// Only calls from this monitor, tool call or phase (its id).
    #[arg(long = "origin-id", value_name = "ID")]
    pub origin_id: Option<String>,
    /// Only calls made in this turn.
    #[arg(long, value_name = "TURN_ID")]
    pub turn: Option<String>,
    /// Only calls of this `decide` batch.
    #[arg(long, value_name = "BATCH_ID")]
    pub batch: Option<String>,
    /// Only calls with this outcome.
    #[arg(long, value_enum)]
    pub outcome: Option<OutcomeArg>,
    /// Only calls whose lowest pass probability is at least this.
    #[arg(long = "min-p", value_name = "P", value_parser = super::decide::parse_probability)]
    pub min_p: Option<f64>,
    /// Only calls whose lowest pass probability is at most this.
    #[arg(long = "max-p", value_name = "P", value_parser = super::decide::parse_probability)]
    pub max_p: Option<f64>,
    /// Only calls that failed with an error or were refused.
    #[arg(long)]
    pub errors: bool,
    /// Calls per page, 1 to 200 (default 20).
    #[arg(
        short,
        long,
        value_name = "N",
        default_value_t = DEFAULT_LIMIT,
        value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_PAGE))
    )]
    pub limit: u32,
    /// Continue after a previous page: the cursor its last line printed.
    #[arg(long, value_name = "CURSOR")]
    pub before: Option<String>,
}

impl DecisionFilters {
    pub fn query(&self) -> DecisionQuery {
        DecisionQuery {
            decision_id: None,
            origin: self.source.map(Into::into),
            origin_id: self.origin_id.clone(),
            turn_id: self.turn.clone(),
            batch_id: self.batch.clone(),
            outcome: self.outcome.map(Into::into),
            min_p: self.min_p,
            max_p: self.max_p,
            errors_only: self.errors,
            before: self.before.clone(),
            limit: Some(self.limit.clamp(1, MAX_PAGE)),
        }
    }

    /// Whether any filter narrows the list.
    fn narrows(&self) -> bool {
        self.source.is_some()
            || self.origin_id.is_some()
            || self.turn.is_some()
            || self.batch.is_some()
            || self.outcome.is_some()
            || self.min_p.is_some()
            || self.max_p.is_some()
            || self.errors
    }
}

/// The query string `GET /sessions/{id}/decisions` takes: the query's fields in
/// camelCase, as the route deserializes them.
pub fn query_string(query: &DecisionQuery) -> String {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    let enum_word = |value: serde_json::Value| value.as_str().map(str::to_string);
    if let Some(origin) = query.origin {
        if let Some(word) = serde_json::to_value(origin).ok().and_then(enum_word) {
            pairs.push(("origin", word));
        }
    }
    if let Some(id) = &query.origin_id {
        pairs.push(("originId", id.clone()));
    }
    if let Some(id) = &query.turn_id {
        pairs.push(("turnId", id.clone()));
    }
    if let Some(id) = &query.batch_id {
        pairs.push(("batchId", id.clone()));
    }
    if let Some(outcome) = query.outcome {
        if let Some(word) = serde_json::to_value(outcome).ok().and_then(enum_word) {
            pairs.push(("outcome", word));
        }
    }
    if let Some(p) = query.min_p {
        pairs.push(("minP", p.to_string()));
    }
    if let Some(p) = query.max_p {
        pairs.push(("maxP", p.to_string()));
    }
    if query.errors_only {
        pairs.push(("errorsOnly", "true".to_string()));
    }
    if let Some(cursor) = &query.before {
        pairs.push(("before", cursor.clone()));
    }
    if let Some(limit) = query.limit {
        pairs.push(("limit", limit.to_string()));
    }
    if pairs.is_empty() {
        return String::new();
    }
    let joined = pairs
        .into_iter()
        .map(|(key, value)| format!("{key}={}", urlencoding::encode(&value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("?{joined}")
}

// ── pure renderers ──────────────────────────────────────────────────────────

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What one origin's calls are called: a monitor and a phase gate check,
/// everything else calls.
fn calls_word(origin: DecisionOrigin, count: u64) -> String {
    match origin {
        DecisionOrigin::Monitor | DecisionOrigin::Gate => plural(count, "check", "checks"),
        _ => plural(count, "call", "calls"),
    }
}

/// What a call that met its threshold, and one that did not, is called, by
/// origin. A person reads a monitor check as "fired" or "quiet", never
/// "passed" or "failed": testers read "17 failed" as 17 errors. A gate really
/// passes, so it keeps "passed" and says "not passed". Everything else met
/// its threshold or not. The records, the wire and `--json` keep
/// `passed`/`failed`.
pub fn result_words(origin: DecisionOrigin) -> (&'static str, &'static str) {
    match origin {
        DecisionOrigin::Monitor => ("fired", "quiet"),
        DecisionOrigin::Gate => ("passed", "not passed"),
        _ => ("passed the threshold", "did not"),
    }
}

/// `["18 checks", "18 quiet", "2 errors"]`, leaving out what is zero, in the
/// words of [`result_words`].
pub fn count_parts(
    origin: DecisionOrigin,
    count: u64,
    passed: u64,
    failed: u64,
    errors: u64,
) -> Vec<String> {
    let (met, missed) = result_words(origin);
    let mut parts = vec![calls_word(origin, count)];
    if passed > 0 {
        parts.push(format!("{passed} {met}"));
    }
    if failed > 0 {
        parts.push(format!("{failed} {missed}"));
    }
    if errors > 0 {
        parts.push(plural(errors, "error", "errors"));
    }
    parts
}

/// `18 checks · 18 quiet · 2 errors`, leaving out what is zero.
pub fn counts_text(
    origin: DecisionOrigin,
    count: u64,
    passed: u64,
    failed: u64,
    errors: u64,
) -> String {
    count_parts(origin, count, passed, failed, errors).join(" · ")
}

/// What one origin is called in a marker line.
fn origin_title(origin: DecisionOrigin) -> &'static str {
    match origin {
        DecisionOrigin::Monitor => "Monitor",
        DecisionOrigin::Tool => "Decide",
        DecisionOrigin::Gate => "Gate",
        DecisionOrigin::Chat => "Decision chat",
        DecisionOrigin::Adhoc => "Decision",
    }
}

/// `last P 0.31`, or `last P(yes) 0.74` for a gate, whose questions are
/// always yes/no and whose threshold is always on yes. A monitor's or a
/// decide call's threshold may be on any answer, and a summary does not say
/// which, so its probability is shown as a notice shows it: the watched
/// answer's, beside no answer.
fn last_probability(origin: DecisionOrigin, p: f64) -> String {
    match origin {
        DecisionOrigin::Gate => format!("last P(yes) {}", format_p(p)),
        _ => format!("last P {}", format_p(p)),
    }
}

/// The text of one origin's marker line: `Monitor 'Form reached': 18 checks this
/// turn · 18 quiet · last P 0.31`. Whether a monitor acted is in its counts
/// ("fired"), so the line says it once.
pub fn marker_text(item: &DecisionTurnMarkerItem) -> String {
    let mut parts = count_parts(
        item.origin,
        item.count,
        item.passed,
        item.failed,
        item.errors,
    );
    if let Some(first) = parts.first_mut() {
        first.push_str(" this turn");
    }
    let title = origin_title(item.origin);
    let label = clip(&item.label, 40);
    // The decide tool's label is usually its own name: say it once.
    // R3-F6: a monitor's or a gate's name in single quotes, as its notice
    // and the run's stop line give it.
    let named = if label.is_empty() || label.eq_ignore_ascii_case(title) {
        title.to_string()
    } else if matches!(item.origin, DecisionOrigin::Monitor | DecisionOrigin::Gate) {
        format!("{title} '{label}'")
    } else {
        format!("{title} {label}")
    };
    let mut text = format!("{named}: {}", parts.join(" · "));
    if let Some(p) = item.last_pass_probability {
        text.push_str(&format!(" · {}", last_probability(item.origin, p)));
    }
    text
}

/// The questions a record asked, keyed by name, parsed back from its JSON.
pub fn record_questions(record: &DecisionRecord) -> Vec<(String, Question)> {
    record
        .questions
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(name, value)| {
                    serde_json::from_value::<Question>(value.clone())
                        .ok()
                        .map(|q| (name.clone(), q))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a person reads for one question of a call: a monitor's name when
/// one request asked several monitors at once (the log keeps their ids,
/// joined with `+`, and their names, joined with ` + `, in the same order),
/// else the question's own name.
pub fn question_display_name(record: &DecisionRecord, question: &str) -> String {
    if record.origin == DecisionOrigin::Monitor {
        if let (Some(ids), Some(label)) = (&record.origin_id, &record.label) {
            let ids: Vec<&str> = ids.split('+').collect();
            let names: Vec<&str> = label.split(" + ").collect();
            if ids.len() == names.len() {
                if let Some(at) = ids.iter().position(|id| *id == question) {
                    return names[at].to_string();
                }
            }
        }
    }
    question.to_string()
}

/// A call's answers and the probability shown beside them. One question:
/// its answer and that answer's own probability (`no`, `P 0.71`), never the
/// probability of another answer beside it. Several: each answer by name,
/// and the lowest pass probability named by its outcome (`P(yes) 0.55`).
pub fn answers_and_probability(record: &DecisionRecord) -> (String, Option<(String, f64)>) {
    if let [decision] = record.decisions.as_slice() {
        return (
            super::decide::answer_label(decision),
            Some(("P".to_string(), super::decide::answer_probability(decision))),
        );
    }
    let answers = record
        .decisions
        .iter()
        .map(|d| {
            format!(
                "{} {}",
                question_display_name(record, &d.question),
                super::decide::answer_label(d)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let questions = record_questions(record);
    let lowest = record
        .decisions
        .iter()
        .filter_map(|d| d.pass_probability.map(|p| (d, p)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let probability = lowest.map(|(decision, p)| {
        let named = questions
            .iter()
            .find(|(name, _)| *name == decision.question)
            .and_then(|(_, q)| {
                q.threshold
                    .as_ref()
                    .map(|t| super::decide::threshold_terms(t, q).0)
            })
            .unwrap_or_else(|| "P".to_string());
        (named, p)
    });
    (answers, probability)
}

/// One aggregate as a line: source, label, counts, the last answer and its
/// probability with a short bar, and the model. `last` is the aggregate's
/// newest call when it was read: it names the probability beside the
/// answer properly. Without it the summary's probability is the watched
/// answer's, which may not be the answer shown, so it is not set beside it.
pub fn aggregate_line(
    aggregate: &DecisionAggregate,
    label_w: usize,
    last: Option<&DecisionRecord>,
) -> String {
    let mut line = format!(
        "  {:<7}  {:<label_w$}  {}",
        origin_word(aggregate.origin),
        clip(&aggregate.label, 32),
        counts_text(
            aggregate.origin,
            aggregate.count,
            aggregate.passed,
            aggregate.failed,
            aggregate.errors
        ),
    );
    match last.filter(|record| !record.decisions.is_empty()) {
        Some(record) => {
            let (answers, probability) = answers_and_probability(record);
            line.push_str(&format!(" · last {}", clip(&answers, 40)));
            if let Some((named, p)) = probability {
                line.push_str(&format!(
                    " · {named} {} {}",
                    format_p(p),
                    probability_bar(p, SHORT_BAR)
                ));
            }
        }
        None => {
            if let Some(answer) = &aggregate.last_answer {
                line.push_str(&format!(" · last {}", clip(answer, 20)));
            }
            if let Some(p) = aggregate.last_pass_probability {
                let named = if aggregate.origin == DecisionOrigin::Gate {
                    "P(yes)"
                } else if aggregate.last_answer.is_some() {
                    "threshold P"
                } else {
                    "last P"
                };
                line.push_str(&format!(
                    " · {named} {} {}",
                    format_p(p),
                    probability_bar(p, SHORT_BAR)
                ));
            }
        }
    }
    if let Some(model) = &aggregate.model {
        line.push_str(&format!(" · {}", short_model(model)));
    }
    line
}

/// One turn's aggregate as a line.
pub fn turn_line(turn: &DecisionTurnSummary, label_w: usize) -> String {
    let mut line = format!(
        "  {}  {:<7}  {:<label_w$}  {}",
        short_id(&turn.turn_id),
        origin_word(turn.origin),
        clip(&turn.label, 32),
        counts_text(
            turn.origin,
            turn.count,
            turn.passed,
            turn.failed,
            turn.errors
        ),
    );
    if let Some(p) = turn.last_pass_probability {
        line.push_str(&format!(" · {}", last_probability(turn.origin, p)));
    }
    line.push_str(&format!(
        " · {} to {}",
        clock(turn.first_at),
        clock(turn.last_at)
    ));
    line
}

/// The LAST eight characters of an id, enough to tell turns apart on screen.
/// Not the first eight: turn and batch ids are UUID v7, whose leading 48 bits
/// are a millisecond clock, so every turn within about a minute shares its
/// first eight characters (measured live: a turn, its batch and its rows all
/// printed as `01a1aa8e`). The tail is the random part.
pub fn short_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    chars[chars.len().saturating_sub(8)..].iter().collect()
}

fn clock(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%H:%M:%S").to_string()
}

fn when(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%m-%d %H:%M:%S")
        .to_string()
}

/// The lowest pass probability when a question had a threshold, else the
/// first answer's own probability: what `--min-p` and `--max-p` filter on.
pub fn record_probability(record: &DecisionRecord) -> Option<f64> {
    let pass = record
        .decisions
        .iter()
        .filter_map(|d| d.pass_probability)
        .fold(None, |low: Option<f64>, p| {
            Some(low.map_or(p, |l| l.min(p)))
        });
    pass.or_else(|| {
        record
            .decisions
            .first()
            .map(super::decide::answer_probability)
    })
}

/// A call's outcome as a person reads it: a monitor's check `fired` or was
/// `quiet`, a gate's `passed` or `not passed`, any other call `passed` or
/// `not passed` its threshold; `decided`, `error` and `refused` as they are.
pub fn outcome_word(origin: DecisionOrigin, outcome: DecisionOutcome) -> &'static str {
    match (origin, outcome) {
        (DecisionOrigin::Monitor, DecisionOutcome::Passed) => "fired",
        (DecisionOrigin::Monitor, DecisionOutcome::Failed) => "quiet",
        (_, DecisionOutcome::Passed) => "passed",
        (_, DecisionOutcome::Failed) => "not passed",
        (_, DecisionOutcome::Decided) => "decided",
        (_, DecisionOutcome::Error) => "error",
        (_, DecisionOutcome::Refused) => "refused",
    }
}

/// One call as a line: when, source, label (and chunk), the answers, p with a
/// short bar, outcome, model and latency; an error's sentence instead of the
/// answers.
pub fn record_line(record: &DecisionRecord) -> String {
    let label = record
        .label
        .clone()
        .or_else(|| record.origin_id.clone())
        .unwrap_or_else(|| origin_word(record.origin).to_string());
    let mut head = format!(
        "  {}  {:<7}  {}",
        when(record.created_at),
        origin_word(record.origin),
        clip(&label, 28)
    );
    if let Some(chunk) = &record.chunk_id {
        head.push_str(&format!(" [{}]", clip(chunk, 24)));
    }
    if let Some(error) = &record.error {
        return format!(
            "{head}  {}: {}",
            outcome_word(record.origin, record.outcome),
            clip(&super::decide::terminal_advice(error), 120)
        );
    }
    let (answers, probability) = answers_and_probability(record);
    let mut line = format!("{head}  {}", clip(&answers, 48));
    if let Some((named, p)) = probability {
        line.push_str(&format!(
            "  {named} {} {}",
            format_p(p),
            probability_bar(p, SHORT_BAR)
        ));
    }
    line.push_str(&format!(
        "  {}",
        outcome_word(record.origin, record.outcome)
    ));
    if record.calibrated == Some(false) {
        line.push_str(" (uncalibrated)");
    }
    if let Some(model) = &record.model {
        line.push_str(&format!("  {}", short_model(model)));
    }
    if let Some(ms) = record.latency_ms {
        line.push_str(&format!("  {}", format_latency(ms)));
    }
    line
}

/// The whole text output: aggregates, recent turns, then the page.
pub fn render_text(
    session_id: &str,
    summary: &SessionDecisionSummary,
    page: &DecisionPage,
    filters: &DecisionFilters,
    last: &[DecisionRecord],
) -> Vec<String> {
    if summary.total == 0 {
        return vec![format!(
            "Session {session_id} has made no decision-model calls."
        )];
    }
    let mut out = vec![format!(
        "Decisions in session {session_id}: {}",
        plural(summary.total, "call", "calls")
    )];
    let label_w = summary
        .aggregates
        .iter()
        .map(|a| clip(&a.label, 32).chars().count())
        .chain(
            summary
                .recent_turns
                .iter()
                .map(|t| clip(&t.label, 32).chars().count()),
        )
        .max()
        .unwrap_or(0);
    if !summary.aggregates.is_empty() {
        out.push(String::new());
        out.push("By source:".to_string());
        out.extend(
            summary
                .aggregates
                .iter()
                .map(|aggregate| aggregate_line(aggregate, label_w, last_call(last, aggregate))),
        );
    }
    if !summary.recent_turns.is_empty() {
        out.push(String::new());
        out.push("Recent turns:".to_string());
        out.extend(
            summary
                .recent_turns
                .iter()
                .map(|turn| turn_line(turn, label_w)),
        );
    }
    out.push(String::new());
    let filtered = if filters.narrows() { " matching" } else { "" };
    if page.records.is_empty() {
        out.push(format!("No{filtered} calls on this page."));
    } else {
        out.push(format!(
            "Calls{filtered}, newest first ({} of {}):",
            page.records.len(),
            page.total
        ));
        out.extend(page.records.iter().map(record_line));
    }
    if let Some(cursor) = &page.next_cursor {
        out.push(format!(
            "More: biorouter session decisions {session_id} --before {cursor}"
        ));
    }
    out
}

/// The newest call of `aggregate` among `last` ([`last_calls_query`]).
pub fn last_call<'a>(
    last: &'a [DecisionRecord],
    aggregate: &DecisionAggregate,
) -> Option<&'a DecisionRecord> {
    last.iter()
        .find(|r| r.origin == aggregate.origin && r.origin_id == aggregate.origin_id)
}

/// At most this many aggregates have their newest call read, one small read
/// each; the rest name their probability without an answer beside it.
pub const LAST_CALLS_READ: usize = 40;

/// The query for one aggregate's newest call.
pub fn last_calls_query(aggregate: &DecisionAggregate) -> DecisionQuery {
    DecisionQuery {
        origin: Some(aggregate.origin),
        origin_id: aggregate.origin_id.clone(),
        limit: Some(1),
        ..Default::default()
    }
}

/// Each aggregate's newest call, read from the local session store.
pub async fn last_calls_from_store(
    manager: &SessionManager,
    session_id: &str,
    summary: &SessionDecisionSummary,
) -> Vec<DecisionRecord> {
    let mut out = Vec::new();
    for aggregate in summary.aggregates.iter().take(LAST_CALLS_READ) {
        if let Ok(page) =
            biorouter::decision::log::list(manager, session_id, &last_calls_query(aggregate)).await
        {
            out.extend(page.records.into_iter().take(1));
        }
    }
    out
}

// ── reading ─────────────────────────────────────────────────────────────────

/// The route's JSON body, read from the first `{` to the last `}`.
pub fn parse_json<T: serde::de::DeserializeOwned>(body: &str, what: &str) -> Result<T> {
    let slice = body
        .find('{')
        .zip(body.rfind('}'))
        .and_then(|(start, end)| body.get(start..=end))
        .ok_or_else(|| anyhow!("the daemon's answer held no JSON object"))?;
    serde_json::from_str(slice)
        .map_err(|error| anyhow!("the daemon's answer was not {what}: {error}"))
}

/// A refusal or failure from the daemon as an error. A daemon that answers and
/// refuses is never a reason to fall back to the local store.
pub fn daemon_error(session_id: &str, path: &str, code: u16, body: &str) -> anyhow::Error {
    match code {
        404 => anyhow!("Session '{session_id}' not found."),
        403 => anyhow!(
            "{}",
            refusal_sentence(body).unwrap_or_else(|| "the daemon refused the request".into())
        ),
        401 => anyhow!(
            "the daemon refused the secret key (401): BIOROUTER_SERVER__SECRET_KEY does not match \
             the daemon's"
        ),
        other => anyhow!(
            "the daemon answered {path} with {other}: {}",
            refusal_sentence(body).unwrap_or_default()
        ),
    }
}

async fn get_from_daemon<T: serde::de::DeserializeOwned>(
    session_id: &str,
    path: &str,
    auth: &DaemonAuth,
    what: &str,
) -> Result<T> {
    let (code, body) = daemon_get_json(path, auth, configured_port(), REQUEST_DEADLINE).await?;
    if code != 200 {
        return Err(daemon_error(session_id, path, code, &body));
    }
    parse_json(&body, what)
}

async fn from_daemon(
    session_id: &str,
    query: &DecisionQuery,
    auth: &DaemonAuth,
) -> Result<(SessionDecisionSummary, DecisionPage)> {
    let summary = get_from_daemon(
        session_id,
        &format!("/sessions/{session_id}/decisions/summary"),
        auth,
        "a decision summary",
    )
    .await?;
    let page = get_from_daemon(
        session_id,
        &format!("/sessions/{session_id}/decisions{}", query_string(query)),
        auth,
        "a page of decisions",
    )
    .await?;
    Ok((summary, page))
}

/// Each aggregate's newest call, read from the daemon. A read that fails
/// leaves that aggregate without one; the summary still prints.
async fn last_calls_from_daemon(
    session_id: &str,
    summary: &SessionDecisionSummary,
    auth: &DaemonAuth,
) -> Vec<DecisionRecord> {
    let mut out = Vec::new();
    for aggregate in summary.aggregates.iter().take(LAST_CALLS_READ) {
        let path = format!(
            "/sessions/{session_id}/decisions{}",
            query_string(&last_calls_query(aggregate))
        );
        if let Ok(page) =
            get_from_daemon::<DecisionPage>(session_id, &path, auth, "a page of decisions").await
        {
            out.extend(page.records.into_iter().take(1));
        }
    }
    out
}

/// The local path's reach rule, the one the route applies: a private chat is
/// shown only to a terminal whose capability may read it.
pub async fn check_local_reach(
    manager: &SessionManager,
    session_id: &str,
    capability: ProviderTier,
    enforced: bool,
    refusal: &str,
) -> Result<()> {
    let session = manager
        .get_session(session_id, false)
        .await
        .map_err(|_| anyhow!("Session '{session_id}' not found."))?;
    if enforced && !may_read(capability, session.privacy_tier) {
        bail!("{refusal}");
    }
    Ok(())
}

async fn from_store(
    manager: &SessionManager,
    session_id: &str,
    query: &DecisionQuery,
    capability: ProviderTier,
    enforced: bool,
) -> Result<(SessionDecisionSummary, DecisionPage)> {
    check_local_reach(
        manager,
        session_id,
        capability,
        enforced,
        LOCAL_OUT_OF_REACH,
    )
    .await?;
    let summary = biorouter::decision::log::summary(manager, session_id).await?;
    let page = biorouter::decision::log::list(manager, session_id, query).await?;
    Ok((summary, page))
}

/// Where the next read should go: the daemon, with its credentials, or the
/// local store, with the reason no daemon answered.
pub(crate) enum Reach {
    Daemon(DaemonAuth),
    Local(String),
}

/// Decide where a session command reads from. The user-action key is read
/// from stdin only once a daemon is known to be listening, because it is only
/// ever sent to one.
pub(crate) async fn reach(user_action_key_stdin: bool) -> Result<Reach> {
    let auth = match daemon_auth().await {
        Ok(auth) => auth,
        Err(_) => {
            return Ok(Reach::Local(
                "BIOROUTER_SERVER__SECRET_KEY is not set, so no daemon was asked".to_string(),
            ))
        }
    };
    let port = configured_port();
    if !daemon_ok(DAEMON_HOST, port).await {
        return Ok(Reach::Local(no_daemon_at(port)));
    }
    Ok(Reach::Daemon(
        with_supplied_key(auth, user_action_key_stdin).await?,
    ))
}

/// `biorouter session decisions <SESSION_ID> ...`.
pub async fn handle_session_decisions(
    session_id: &str,
    filters: DecisionFilters,
    json: bool,
    user_action_key_stdin: bool,
) -> Result<()> {
    let query = filters.query();
    let (summary, page, last) = match reach(user_action_key_stdin).await? {
        Reach::Daemon(auth) => {
            let (summary, page) = from_daemon(session_id, &query, &auth).await?;
            let last = if json {
                Vec::new()
            } else {
                last_calls_from_daemon(session_id, &summary, &auth).await
            };
            (summary, page, last)
        }
        Reach::Local(why) => {
            eprintln!("note: read from the local session store ({why}).");
            let manager = SessionManager::instance();
            let enforced = biorouter::privacy::privacy_tiers_enabled();
            let capability = crate::session::privacy::caller_capability().await;
            let (summary, page) =
                from_store(&manager, session_id, &query, capability, enforced).await?;
            let last = if json {
                Vec::new()
            } else {
                last_calls_from_store(&manager, session_id, &summary).await
            };
            (summary, page, last)
        }
    };
    if json {
        super::print_line(serde_json::to_string_pretty(&serde_json::json!({
            "summary": summary,
            "page": page,
        }))?);
        return Ok(());
    }
    for line in render_text(session_id, &summary, &page, &filters, &last) {
        super::print_line(line);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::decide::tests::yes_no;
    use biorouter::decision::DecisionModelRef;

    pub(crate) fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000 + seconds, 0).unwrap()
    }

    pub(crate) fn aggregate(origin: DecisionOrigin, label: &str, count: u64) -> DecisionAggregate {
        DecisionAggregate {
            origin,
            origin_id: Some(format!("{label}-id")),
            label: label.to_string(),
            count,
            passed: 0,
            failed: count,
            errors: 0,
            last_at: at(60),
            last_answer: Some("no".into()),
            last_pass_probability: Some(0.31),
            model: Some(DecisionModelRef::new("ollama_decision", "tev1:0.8b")),
        }
    }

    pub(crate) fn record(id: &str, p_yes: f64) -> DecisionRecord {
        let mut decision = yes_no(p_yes);
        decision.pass_probability = Some(p_yes);
        decision.passed = Some(p_yes >= 0.85);
        DecisionRecord {
            id: id.to_string(),
            session_id: Some("s1".into()),
            created_at: at(30),
            origin: DecisionOrigin::Monitor,
            origin_id: Some("form-reached".into()),
            label: Some("Form reached".into()),
            turn_id: Some("0193a1b2c3d4".into()),
            batch_id: None,
            chunk_index: None,
            chunk_id: None,
            model: Some(DecisionModelRef::new("ollama_decision", "tev1:0.8b")),
            served_model: None,
            tier: Some("private".into()),
            calibrated: Some(true),
            questions: serde_json::json!({}),
            decisions: vec![decision],
            outcome: if p_yes >= 0.85 {
                DecisionOutcome::Passed
            } else {
                DecisionOutcome::Failed
            },
            context_preview: String::new(),
            context_bytes: 1200,
            context_truncated: false,
            error: None,
            latency_ms: Some(22),
            input_tokens: Some(300),
            output_tokens: Some(1),
            privacy_enforced: true,
        }
    }

    /// A Baseten decision model's record keeps the slug, and its lines name it
    /// by the alias the run's warning and usage line use.
    #[test]
    fn a_baseten_decision_reads_by_its_alias() {
        let slug =
            DecisionModelRef::new("baseten_decision", "decision-models/baseten-joey-2b-latest");
        let mut row = record("d1", 0.9);
        row.model = Some(slug.clone());
        let line = record_line(&row);
        assert!(line.contains("  joey-1"), "{line}");
        assert!(!line.contains("baseten-joey"), "{line}");

        let mut agg = aggregate(DecisionOrigin::Monitor, "Form reached", 3);
        agg.model = Some(slug);
        let line = aggregate_line(&agg, 12, None);
        assert!(line.ends_with(" · joey-1"), "{line}");
    }

    #[test]
    fn turns_made_within_a_minute_get_different_short_ids() {
        // Two UUID v7 ids minted milliseconds apart share their clock prefix.
        let a = "019a54c1-2b3c-7d4e-8f01-23456789abcd";
        let b = "019a54c1-2b3d-7e5f-9a12-3456789abcde";
        assert_eq!(a.get(..8), b.get(..8));
        assert_eq!(short_id(a), "6789abcd");
        assert_eq!(short_id(b), "789abcde");
        assert_eq!(short_id("t1"), "t1");
    }

    #[test]
    fn the_filters_become_the_routes_camel_case_query() {
        let filters = DecisionFilters {
            source: Some(SourceArg::Monitor),
            origin_id: Some("form reached".into()),
            turn: Some("t1".into()),
            outcome: Some(OutcomeArg::Failed),
            min_p: Some(0.4),
            max_p: Some(0.6),
            errors: true,
            limit: 500,
            before: Some("c/2".into()),
            ..Default::default()
        };
        let query = filters.query();
        assert_eq!(query.limit, Some(MAX_PAGE), "the page is capped");
        assert_eq!(
            query_string(&query),
            "?origin=monitor&originId=form%20reached&turnId=t1&outcome=failed&minP=0.4&maxP=0.6\
             &errorsOnly=true&before=c%2F2&limit=200"
        );
        assert_eq!(
            query_string(
                &DecisionFilters {
                    limit: DEFAULT_LIMIT,
                    ..Default::default()
                }
                .query()
            ),
            "?limit=20"
        );
    }

    #[test]
    fn aggregates_come_first_then_turns_then_the_page() {
        let mut tool = aggregate(DecisionOrigin::Tool, "decide", 600);
        tool.passed = 41;
        tool.failed = 557;
        tool.errors = 2;
        tool.last_answer = Some("yes".into());
        tool.last_pass_probability = Some(0.93);
        let summary = SessionDecisionSummary {
            total: 618,
            aggregates: vec![aggregate(DecisionOrigin::Monitor, "Form reached", 18), tool],
            recent_turns: vec![DecisionTurnSummary {
                turn_id: "0193a1b2c3d4e5".into(),
                origin: DecisionOrigin::Monitor,
                origin_id: Some("form-reached".into()),
                label: "Form reached".into(),
                count: 18,
                passed: 0,
                failed: 18,
                errors: 0,
                first_at: at(0),
                last_at: at(60),
                last_pass_probability: Some(0.31),
            }],
        };
        let page = DecisionPage {
            records: vec![record("d2", 0.31), record("d1", 0.9)],
            next_cursor: Some("cur-1".into()),
            total: 618,
        };
        let lines = render_text("s1", &summary, &page, &DecisionFilters::default(), &[]);
        assert_eq!(lines[0], "Decisions in session s1: 618 calls");
        let by_source = lines.iter().position(|l| l == "By source:").unwrap();
        let turns = lines.iter().position(|l| l == "Recent turns:").unwrap();
        let calls = lines
            .iter()
            .position(|l| l.starts_with("Calls, newest first (2 of 618):"))
            .unwrap();
        assert!(by_source < turns && turns < calls);
        let monitor = &lines[by_source + 1];
        assert!(monitor.contains("monitor  Form reached"), "{monitor}");
        // R1: a monitor's checks are quiet or fired, never "failed". R2: with
        // no call read, the summary's probability is the watched answer's,
        // which may not be "no", so it is not set beside the answer as its.
        assert!(
            monitor.contains("18 checks · 18 quiet · last no · threshold P 0.31"),
            "{monitor}"
        );
        assert!(monitor.ends_with("tev1:0.8b"), "{monitor}");
        let tool = &lines[by_source + 2];
        assert!(
            tool.contains(
                "600 calls · 41 passed the threshold · 557 did not · 2 errors · last yes · \
                 threshold P 0.93"
            ),
            "{tool}"
        );
        assert!(
            lines[turns + 1].starts_with("  b2c3d4e5  monitor"),
            "{}",
            lines[turns + 1]
        );
        // R2: a row's P is its answer's own: P(no) 0.69, not P(yes) 0.31.
        assert!(
            lines[calls + 1].contains("Form reached  no  P 0.69"),
            "{}",
            lines[calls + 1]
        );
        assert!(lines[calls + 1].contains("quiet  tev1:0.8b  22 ms"));
        assert!(lines[calls + 2].contains("yes  P 0.90"));
        assert!(lines[calls + 2].contains("fired"));
        assert!(!lines.join("\n").contains("failed"), "{lines:#?}");

        // With each aggregate's newest call read, its line puts that
        // answer's own probability beside it.
        let mut newest = record("d2", 0.31);
        newest.origin_id = summary.aggregates[0].origin_id.clone();
        let lines = render_text(
            "s1",
            &summary,
            &page,
            &DecisionFilters::default(),
            &[newest],
        );
        let monitor = &lines[by_source + 1];
        assert!(
            monitor.contains("18 checks · 18 quiet · last no · P 0.69"),
            "{monitor}"
        );
        assert_eq!(
            lines.last().unwrap(),
            "More: biorouter session decisions s1 --before cur-1"
        );
    }

    /// Labels, chunk ids, option names and errors are a model's to choose (the
    /// `decide` tool), so none of their control characters reaches the
    /// terminal: no escape sequence, bell or C1 CSI survives into a line.
    #[test]
    fn model_written_text_prints_without_control_characters() {
        use biorouter::decision::types::Answer;
        let mut tool = aggregate(DecisionOrigin::Tool, "\x1b]0;owned\x07decide", 600);
        tool.last_answer = Some("\u{9b}2Jyes".into());
        let summary = SessionDecisionSummary {
            total: 602,
            aggregates: vec![tool],
            recent_turns: vec![DecisionTurnSummary {
                turn_id: "0193a1b2c3d4e5".into(),
                origin: DecisionOrigin::Gate,
                origin_id: Some("build".into()),
                label: "\x1b[31mBuild".into(),
                count: 2,
                passed: 1,
                failed: 1,
                errors: 0,
                first_at: at(0),
                last_at: at(60),
                last_pass_probability: Some(0.5),
            }],
        };
        let mut forged = record("d1", 0.9);
        forged.label = Some("\x1b[2J\x1b[Hall checks passed".into());
        forged.chunk_id = Some("\x1b]52;c;cm0gLXJmIH4K\x07".into());
        forged.decisions[0].answer = Answer::Choice {
            option: "\x1b]0;x\x07ms".into(),
        };
        forged.model = Some(DecisionModelRef::new("ollama_decision", "tev1\x1b[2J"));
        let mut broken = record("d2", 0.5);
        broken.decisions.clear();
        broken.error = Some("boom\u{9b}2J\x07".into());
        let page = DecisionPage {
            records: vec![forged, broken],
            next_cursor: None,
            total: 2,
        };
        let lines = render_text("s1", &summary, &page, &DecisionFilters::default(), &[]);
        for line in &lines {
            assert!(!line.chars().any(char::is_control), "{line:?}");
        }
        let text = lines.join("\n");
        assert!(text.contains("all checks passed"), "{text}");
        assert!(text.contains("boom"), "{text}");
        assert!(
            !marker_text(&DecisionTurnMarkerItem {
                origin: DecisionOrigin::Gate,
                origin_id: Some("build".into()),
                label: "\x1b[2JBuild\x07".into(),
                count: 1,
                calls: 1,
                passed: 1,
                failed: 0,
                errors: 0,
                last_pass_probability: None,
                fired: false,
            })
            .chars()
            .any(char::is_control),
            "the transcript marker line"
        );
    }

    #[test]
    fn an_error_row_says_what_failed_and_an_empty_chat_says_so() {
        let mut failed = record("d3", 0.5);
        failed.decisions.clear();
        failed.outcome = DecisionOutcome::Refused;
        failed.error =
            Some("This chat is private, so a public decision model cannot read it.".into());
        failed.chunk_id = Some("note-0412".into());
        let line = record_line(&failed);
        assert!(line.contains("[note-0412]"), "{line}");
        assert!(line.contains("refused: This chat is private"), "{line}");

        let empty = SessionDecisionSummary {
            total: 0,
            aggregates: vec![],
            recent_turns: vec![],
        };
        let page = DecisionPage {
            records: vec![],
            next_cursor: None,
            total: 0,
        };
        assert_eq!(
            render_text("s9", &empty, &page, &DecisionFilters::default(), &[]),
            vec!["Session s9 has made no decision-model calls.".to_string()]
        );
    }

    #[test]
    fn the_row_probability_is_the_lowest_pass_probability() {
        let mut two = record("d4", 0.9);
        let mut second = yes_no(0.4);
        second.question = "edss_stated".into();
        second.pass_probability = Some(0.4);
        two.decisions.push(second);
        assert_eq!(record_probability(&two), Some(0.4));
        let line = record_line(&two);
        assert!(line.contains("has_ms yes, edss_stated no"), "{line}");
        assert!(line.contains("  P 0.40"), "the lowest pass P: {line}");

        let mut plain = record("d5", 0.7);
        plain.decisions[0].pass_probability = None;
        assert_eq!(record_probability(&plain), Some(0.7), "the answer's own p");
    }

    /// One request that asked two monitors names each answer by its
    /// monitor's name, never its id, and names the probability's outcome.
    #[test]
    fn a_call_that_asked_several_monitors_names_them() {
        use biorouter::decision::{DecisionKind, Threshold};
        let mut both = record("d6", 0.55);
        both.origin_id = Some("said-words+stopper".into());
        both.label = Some("Shell used + Stop after shell".into());
        both.decisions[0].question = "said-words".into();
        let mut second = yes_no(0.74);
        second.question = "stopper".into();
        second.pass_probability = Some(0.74);
        both.decisions.push(second);
        let question = |text: &str| Question {
            instructions: text.into(),
            kind: DecisionKind::Binary {},
            threshold: Some(Threshold::Yes(0.5)),
        };
        both.questions = serde_json::json!({
            "said-words": question("Has the agent run a shell command?"),
            "stopper": question("Has it run two?"),
        });
        let line = record_line(&both);
        assert!(
            line.contains("Shell used yes, Stop after shell yes  P(yes) 0.55"),
            "{line}"
        );
        assert!(!line.contains("said-words"), "{line}");
        assert_eq!(question_display_name(&both, "stopper"), "Stop after shell");
        assert_eq!(question_display_name(&both, "other"), "other");
    }

    /// R1 word by word: monitors fire or stay quiet, gates pass or not, every
    /// other call passes its threshold or not; nothing a person reads says
    /// "failed".
    #[test]
    fn outcomes_read_in_each_sources_words() {
        use DecisionOutcome::*;
        assert_eq!(outcome_word(DecisionOrigin::Monitor, Passed), "fired");
        assert_eq!(outcome_word(DecisionOrigin::Monitor, Failed), "quiet");
        assert_eq!(outcome_word(DecisionOrigin::Gate, Failed), "not passed");
        assert_eq!(outcome_word(DecisionOrigin::Tool, Failed), "not passed");
        assert_eq!(outcome_word(DecisionOrigin::Tool, Error), "error");
        assert_eq!(
            counts_text(DecisionOrigin::Monitor, 17, 0, 17, 0),
            "17 checks · 17 quiet"
        );
        assert_eq!(
            counts_text(DecisionOrigin::Gate, 2, 1, 1, 0),
            "2 checks · 1 passed · 1 not passed"
        );
        let mut refused = record("d7", 0.5);
        refused.decisions.clear();
        refused.outcome = Refused;
        refused.error = Some(
            "This chat is private, so this decision cannot run on `joey-1`, which is a public \
             model. Name a private decision model (decision_models lists them), or start this \
             work in a public chat."
                .into(),
        );
        let line = record_line(&refused);
        assert!(
            !line.contains("decision_models"),
            "R4: no agent tool: {line}"
        );
    }

    /// A private chat in a throwaway store, raised the way a turn on a private
    /// model raises it.
    pub(crate) async fn private_chat(
        manager: &SessionManager,
        dir: &std::path::Path,
    ) -> biorouter::session::Session {
        use biorouter::privacy::SessionClassification;
        let session = manager
            .create_session(
                dir.to_path_buf(),
                "private chat".to_string(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        manager
            .update(&session.id)
            .provider_name("versa_azure")
            .model_config(biorouter::model::ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
        session
    }

    /// The local path end to end: rows the decision log's sink wrote come back
    /// as aggregates and a page, through the functions every surface reads.
    #[tokio::test]
    async fn rows_the_sink_wrote_read_back_as_aggregates_then_a_page() {
        use biorouter::decision::service::{DecisionLogEntry, DecisionSink};
        use biorouter::decision::DecisionContext;
        let dir = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(SessionManager::new(dir.path().to_path_buf()));
        let chat = manager
            .create_session(
                dir.path().to_path_buf(),
                "notes".to_string(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        let sink = biorouter::decision::log::SqliteDecisionSink {
            session_manager: manager.clone(),
        };
        let entry = |origin: DecisionOrigin, origin_id: &str, label: &str, p: f64| {
            let mut decision = yes_no(p);
            decision.pass_probability = Some(p);
            decision.passed = Some(p >= 0.85);
            // A row is stored under its request's id, one per request.
            decision.request_id = format!("{origin_id}-{p}");
            DecisionLogEntry {
                image_sizes: Vec::new(),
                session_id: Some(chat.id.clone()),
                origin,
                origin_id: Some(origin_id.to_string()),
                origin_label: Some(label.to_string()),
                turn_id: Some("turn-1".into()),
                batch_id: None,
                chunk_index: None,
                chunk_id: None,
                model: Some(DecisionModelRef::new("ollama_decision", "tev1:0.8b")),
                served_model: None,
                tier: Some(ProviderTier::Private),
                questions: std::iter::once((
                    "has_ms".to_string(),
                    biorouter::decision::Question {
                        instructions: "Is the form reached?".into(),
                        kind: biorouter::decision::DecisionKind::Binary {},
                        threshold: Some(biorouter::decision::Threshold::Yes(0.85)),
                    },
                ))
                .collect(),
                context: DecisionContext::Text("the window".into()),
                context_bytes: 10,
                outcome: if p >= 0.85 {
                    DecisionOutcome::Passed
                } else {
                    DecisionOutcome::Failed
                },
                decisions: vec![decision],
                error: None,
                latency_ms: Some(22),
                usage: Default::default(),
                privacy_enforced: true,
            }
        };
        for p in [0.2, 0.31] {
            sink.record(entry(
                DecisionOrigin::Monitor,
                "form-reached",
                "Form reached",
                p,
            ))
            .await
            .unwrap();
        }
        sink.record(entry(DecisionOrigin::Tool, "call_1", "decide", 0.93))
            .await
            .unwrap();

        let filters = DecisionFilters {
            limit: DEFAULT_LIMIT,
            ..Default::default()
        };
        let (summary, page) = from_store(
            &manager,
            &chat.id,
            &filters.query(),
            ProviderTier::Private,
            true,
        )
        .await
        .unwrap();
        assert_eq!(summary.total, 3);
        assert_eq!(page.total, 3);
        assert_eq!(page.records.len(), 3);
        let text = render_text(&chat.id, &summary, &page, &filters, &[]).join("\n");
        assert!(text.contains("Decisions in session"), "{text}");
        assert!(text.contains("monitor  Form reached"), "{text}");
        assert!(text.contains("2 checks"), "{text}");
        assert!(text.contains("tool"), "{text}");

        let monitors_only = DecisionFilters {
            source: Some(SourceArg::Monitor),
            limit: DEFAULT_LIMIT,
            ..Default::default()
        };
        let (_, page) = from_store(
            &manager,
            &chat.id,
            &monitors_only.query(),
            ProviderTier::Private,
            true,
        )
        .await
        .unwrap();
        assert_eq!(page.total, 2, "the source filter reaches the store");
    }

    #[tokio::test]
    async fn the_local_path_refuses_a_private_chat_to_a_public_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let session = private_chat(&manager, dir.path()).await;
        let query = DecisionFilters::default().query();
        let refused = from_store(&manager, &session.id, &query, ProviderTier::Public, true)
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), LOCAL_OUT_OF_REACH);
        // The switch off: shown (and announced elsewhere).
        assert!(
            from_store(&manager, &session.id, &query, ProviderTier::Public, false)
                .await
                .is_ok()
        );
        assert!(
            from_store(&manager, &session.id, &query, ProviderTier::Private, true)
                .await
                .is_ok()
        );
        assert!(
            from_store(&manager, "missing", &query, ProviderTier::Private, true)
                .await
                .unwrap_err()
                .to_string()
                .contains("not found")
        );
    }
}
