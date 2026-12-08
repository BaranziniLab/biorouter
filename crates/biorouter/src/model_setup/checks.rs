//! What one check does, and the job that runs checks.
//!
//! - A check is a few short requests against one target, each step with its own
//!   timeout ([`LiveChecker`]). It sends no chat content: a fixed prompt, a fixed
//!   tool, a fixed decision.
//! - Every check that builds a chat provider builds it through
//!   [`build_for_check`], the one constructor site the Gate H census in
//!   `privacy_guard_wiring.rs` counts for model setup. A decision model's check
//!   goes through the decision service, which builds its provider at its own
//!   counted site; a speech model's goes through the dictation service.
//! - A result never holds a configuration value. Its sentences are Biorouter's
//!   own and its class is a [`ProviderErrorKind`] wire code; a provider's
//!   response body and error text are never copied. The one thing read from
//!   that text is when a plan's usage limit resets, kept only when it reads as
//!   a time ([`UsageLimit`]).
//! - [`CheckJobs`] runs checks in the daemon: at most four targets at once, a
//!   second request for a target joins the one running, and a target is
//!   cancelled when no caller is left waiting on it.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;

use super::store::{Store, WriteOutcome};
use super::{CheckTarget, KeyMap, TargetKind};
use crate::config::Config;
use crate::conversation::message::{Message, MessageContent};
use crate::model::ModelConfig;
use crate::providers::base::Provider;
use crate::providers::coding_agent::discovery::{self, AuthState, CodingAgentKind};
use crate::providers::errors::{ProviderError, ProviderErrorKind};

/// How long building a provider from saved settings may take.
pub const BUILT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the provider's own credential check may take.
pub const CREDENTIALS_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the reply and tool call requests may take each.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a coding agent's one turn may take.
pub const CODING_AGENT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long Llama Server may take to load a model and answer: a 19 GB model
/// read cold from disk takes minutes, and the provider's own idle bound ends
/// a server that stops answering sooner.
pub const WARM_UP_TIMEOUT: Duration = Duration::from_secs(900);
/// How long a speech model's verification and self test may take each.
pub const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);
/// At most this many targets are checked at once, across every job.
pub const MAX_RUNNING_TARGETS: usize = 4;

/// The fixed prompt of the Reply step.
pub const REPLY_PROMPT: &str = "Reply with the word OK.";
/// The output budget of the Reply step.
pub const REPLY_MAX_TOKENS: i32 = 64;
/// The fixed prompt of the Tool call step, offered only the sample
/// `get_weather` tool.
pub const TOOL_PROMPT: &str = "Use the get_weather tool to get the weather in San Francisco.";
/// The output budget of the Tool call step.
pub const TOOL_MAX_TOKENS: i32 = 256;
/// The tool the Tool call step offers, from `provider_test.rs`.
pub const CHECK_TOOL: &str = "get_weather";
const CHECK_SYSTEM: &str = "You are a connection check. Do exactly what the user asks.";
const WARM_UP_SYSTEM: &str = "You are a local model warm-up check. Reply with OK.";
const WARM_UP_PROMPT: &str = "Reply with exactly OK.";
const WARM_UP_MAX_TOKENS: i32 = 256;

/// The Tool call step's warning: the model answered with text.
pub const NO_TOOL_CALL: &str = "Answers, but did not call a tool when asked.";
/// A target's note when its settings changed while it was being checked.
pub const SETTINGS_CHANGED: &str = "Settings changed while checking; check again.";
/// A local model's row check, while a chat's reply holds the server.
pub const WAITING_FOR_CHAT: &str = "Waiting for the chat's reply to finish";
/// Check all leaves out a Llama Server model that is not loaded.
pub const NOT_LOADED: &str = "not loaded; check it on its row";
/// Check all leaves out a local model a chat is using.
pub const IN_USE: &str = "in use by a chat";

/// How a check, or one step of it, came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Works.
    Passed,
    /// Limited: the required steps passed and one warned.
    Warning,
    /// Needs attention.
    Failed,
    /// Not run. A whole check that is Skipped was stopped, and is never kept.
    Skipped,
}

/// One step of a check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StepResult {
    pub name: String,
    pub outcome: Outcome,
    /// One line, Biorouter's own words.
    pub sentence: String,
    /// The error class, a [`ProviderErrorKind`] wire code, when the step failed
    /// for a reason that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    pub elapsed_ms: u64,
}

impl StepResult {
    pub fn new(name: &str, outcome: Outcome, sentence: &str, elapsed_ms: u64) -> Self {
        Self {
            name: name.to_string(),
            outcome,
            sentence: sentence.to_string(),
            class: None,
            elapsed_ms,
        }
    }
}

/// One check's result: the record every kind shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelCheck {
    pub target: CheckTarget,
    /// The model the check used. A row whose model now differs reads Not
    /// checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub outcome: Outcome,
    pub steps: Vec<StepResult>,
    /// One sentence naming the setting or command that fixes the first failed
    /// or warned step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    pub started_at: DateTime<Utc>,
    pub checked_at: DateTime<Utc>,
}

impl ModelCheck {
    #[cfg(test)]
    pub(crate) fn passed_for_tests(target: CheckTarget, started_at: DateTime<Utc>) -> Self {
        Self {
            target,
            model: None,
            outcome: Outcome::Passed,
            steps: vec![StepResult::new("Reply", Outcome::Passed, "It answered.", 1)],
            fix: None,
            started_at,
            checked_at: started_at,
        }
    }
}

/// What the provider said when asked whether it accepts a credential, for the
/// candidate check `/config/check_provider` runs before a key is saved, and
/// for a check's Credentials step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Candidate {
    /// The provider did not reject the credentials: it accepted them, or it has
    /// no way to be asked and answered something that says nothing about them.
    Accepted,
    /// The provider rejected the credentials. `message` is the provider's own
    /// words, for the person who typed the key, in the reply to that request
    /// only. It is never stored and never put in a check result.
    Rejected {
        class: ProviderErrorKind,
        message: String,
    },
    /// No usable answer: the address could not be reached, did not answer in
    /// time, failed on its side, or is limiting requests.
    Unreachable { class: ProviderErrorKind },
}

/// Ask `provider` whether it accepts its credentials, within `timeout`. The
/// call is the provider's own `check_credentials`: its model listing by
/// default, and for the Versa gateways, which have none, a probe the gateway
/// authenticates without running a model. Only an authentication failure is a
/// rejection.
pub async fn candidate(provider: &dyn Provider, timeout: Duration) -> Candidate {
    match tokio::time::timeout(timeout, provider.check_credentials()).await {
        Ok(Ok(())) => Candidate::Accepted,
        Ok(Err(ProviderError::Authentication(message))) => Candidate::Rejected {
            class: ProviderErrorKind::Auth,
            message: message.trim().to_string(),
        },
        Ok(Err(error)) => match error.kind() {
            class @ (ProviderErrorKind::Network
            | ProviderErrorKind::Server
            | ProviderErrorKind::RateLimit) => Candidate::Unreachable { class },
            _ => Candidate::Accepted,
        },
        Err(_) => Candidate::Unreachable {
            class: ProviderErrorKind::Network,
        },
    }
}

/// A provider a check built: the generic trait object, or the two local
/// providers whose checks call their own methods (Ollama's readiness, Llama
/// Server's warm-up).
pub enum Built {
    Chat(Arc<dyn Provider>),
    Ollama(Arc<crate::providers::ollama::OllamaProvider>),
    Llama(Arc<crate::providers::llamacpp::LlamaCppProvider>),
}

impl Built {
    pub fn provider(&self) -> Arc<dyn Provider> {
        match self {
            Built::Chat(provider) => provider.clone(),
            Built::Ollama(provider) => provider.clone(),
            Built::Llama(provider) => provider.clone(),
        }
    }
}

/// Build the provider a check of `target` sends to, from saved settings.
///
/// ⚠ **The one place model setup constructs a provider** (Gate H): the census
/// `model_checks_build_providers_in_one_place` in `privacy_guard_wiring.rs`
/// fails on a constructor anywhere else under `model_setup/`. The provider it
/// builds carries no conversation, and it is reached only from a person's
/// click, a confirmed card or the end of a setup card. It calls the
/// constructors `check_provider` and the agent's bind use, so a check reaches
/// the address a chat would.
pub async fn build_for_check(target: &CheckTarget, model: Option<&str>) -> anyhow::Result<Built> {
    match (target.kind, target.provider.as_str(), model) {
        (TargetKind::Chat, "ollama", Some(model)) => {
            let config = ModelConfig::new(model)?;
            let provider = crate::providers::ollama::OllamaProvider::from_env(config).await?;
            Ok(Built::Ollama(Arc::new(provider)))
        }
        (TargetKind::Chat, "llamacpp", Some(model)) => {
            let config = ModelConfig::new(model)?
                .with_temperature(Some(0.0))
                .with_max_tokens(Some(WARM_UP_MAX_TOKENS));
            let provider = crate::providers::llamacpp::LlamaCppProvider::from_env(config).await?;
            Ok(Built::Llama(Arc::new(provider)))
        }
        (_, provider, Some(model)) => Ok(Built::Chat(
            crate::providers::create(provider, ModelConfig::new(model)?).await?,
        )),
        (_, provider, None) => Ok(Built::Chat(
            crate::providers::create_with_default_model(provider).await?,
        )),
    }
}

/// The model a check of a chat target uses now: the one the target names,
/// else `BIOROUTER_MODEL` when the provider is `BIOROUTER_PROVIDER`, else the
/// provider's default.
pub fn resolve_chat_model(target: &CheckTarget, default_model: Option<&str>) -> Option<String> {
    if let Some(model) = target.model.as_deref().filter(|model| !model.is_empty()) {
        return Some(model.to_string());
    }
    let config = Config::global();
    let chosen = config
        .get_param::<String>("BIOROUTER_PROVIDER")
        .ok()
        .filter(|provider| provider == &target.provider)
        .and_then(|_| config.get_param::<String>("BIOROUTER_MODEL").ok())
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty());
    chosen.or_else(|| {
        default_model
            .filter(|model| !model.is_empty())
            .map(str::to_string)
    })
}

/// What a running check reports as it goes.
#[derive(Debug, Clone)]
pub enum Progress {
    /// The check waits for something outside it (a chat's reply on a local
    /// server), with the line to show; `None` when the wait is over.
    Waiting(Option<&'static str>),
    /// A step started.
    Started(&'static str),
    /// A step ended.
    Finished(StepResult),
}

pub type ProgressSink = Arc<dyn Fn(Progress) + Send + Sync>;

/// Which configuration names a target reads, as of now.
pub type Reads = Arc<dyn Fn(&CheckTarget, &str) -> bool + Send + Sync>;

/// Runs one target's check. [`LiveChecker`] in the daemon; a fake in tests.
#[async_trait]
pub trait Checker: Send + Sync + 'static {
    async fn check(
        &self,
        target: &CheckTarget,
        cancel: CancellationToken,
        progress: ProgressSink,
    ) -> ModelCheck;

    /// The staleness rule's map from names to targets, read when a result is
    /// about to be kept.
    async fn reads(&self) -> Reads;
}

struct Pass<T> {
    outcome: Outcome,
    sentence: String,
    fix: Option<String>,
    value: T,
}

struct Fail {
    sentence: String,
    class: Option<ProviderErrorKind>,
    fix: Option<String>,
}

type Answer<T> = Result<Pass<T>, Fail>;

fn pass<T>(sentence: impl Into<String>, value: T) -> Answer<T> {
    Ok(Pass {
        outcome: Outcome::Passed,
        sentence: sentence.into(),
        fix: None,
        value,
    })
}

fn warn<T>(sentence: impl Into<String>, fix: Option<String>, value: T) -> Answer<T> {
    Ok(Pass {
        outcome: Outcome::Warning,
        sentence: sentence.into(),
        fix,
        value,
    })
}

fn fail<T>(
    sentence: impl Into<String>,
    class: Option<ProviderErrorKind>,
    fix: Option<String>,
) -> Answer<T> {
    Err(Fail {
        sentence: sentence.into(),
        class,
        fix,
    })
}

/// Where the fix for a failed step is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Chat,
    Decision,
    Speech,
}

impl Place {
    fn for_target(target: &CheckTarget) -> Self {
        match target.kind {
            TargetKind::Decision => Place::Decision,
            TargetKind::Speech => Place::Speech,
            TargetKind::Chat | TargetKind::CodingAgent => Place::Chat,
        }
    }

    fn settings(self, display: &str) -> String {
        match self {
            Place::Chat => format!("Set up… for {display} (Models > Chat models)"),
            Place::Decision => format!("{display} in Models > Decision models"),
            Place::Speech => format!("{display} in Models > Speech models"),
        }
    }
}

/// Biorouter's sentence for a provider error of `class`.
fn class_sentence(class: ProviderErrorKind) -> &'static str {
    match class {
        ProviderErrorKind::Auth => "The key was not accepted.",
        ProviderErrorKind::RateLimit => "The provider is limiting requests right now.",
        ProviderErrorKind::Quota => "The account has no credit left.",
        ProviderErrorKind::Server => "The provider had a server error.",
        ProviderErrorKind::Network => "The provider could not be reached.",
        ProviderErrorKind::ContextLength => "The request was too long for the model.",
        ProviderErrorKind::InvalidRequest => "The provider refused the request.",
        ProviderErrorKind::ModelUnavailable => "The provider does not offer this model.",
        ProviderErrorKind::Policy => "The provider refused the request under its content policy.",
        ProviderErrorKind::Other => "The request failed.",
    }
}

/// The fix for a provider error of `class`: one sentence naming the setting.
fn class_fix(class: ProviderErrorKind, display: &str, place: Place) -> String {
    let settings = place.settings(display);
    match class {
        ProviderErrorKind::Auth => match place {
            Place::Chat => format!(
                "{display} did not accept the key. Enter it again with Set up… (Models > Chat \
                 models)."
            ),
            _ => format!("{display} did not accept the key. Check {settings}."),
        },
        ProviderErrorKind::RateLimit => {
            format!("{display} is limiting requests. Wait a minute, then check again.")
        }
        ProviderErrorKind::Quota => format!(
            "{display} says the account has no credit left. Check its billing, then check again."
        ),
        ProviderErrorKind::Server => {
            format!("{display} had a server error. Check again later.")
        }
        ProviderErrorKind::Network => format!(
            "{display} could not be reached. Check its address with {settings} and your network, \
             then check again."
        ),
        ProviderErrorKind::ModelUnavailable => {
            format!("{display} does not offer the chosen model. Choose another with {settings}.")
        }
        ProviderErrorKind::ContextLength
        | ProviderErrorKind::InvalidRequest
        | ProviderErrorKind::Policy
        | ProviderErrorKind::Other => {
            format!("{display} refused the check. Check its settings with {settings}.")
        }
    }
}

fn provider_failure<T>(error: &ProviderError, display: &str, place: Place) -> Answer<T> {
    // A plan's usage limit has no class of its own: it is a limit that lifts
    // with time, so it is a rate limit, but "wait a minute" would be wrong for
    // a weekly one. Name the limit, and when it resets when the text says so.
    if let Some(limit) = UsageLimit::read(&error.to_string()) {
        return fail(
            format!("The account hit its {}.", limit.limit),
            Some(ProviderErrorKind::RateLimit),
            Some(limit.fix(display)),
        );
    }
    let class = error.kind();
    fail(
        class_sentence(class),
        Some(class),
        Some(class_fix(class, display, place)),
    )
}

/// A plan's usage limit, as a coding agent's command line reports it: "You've
/// hit your weekly limit, resets Dec 10 at 8am (America/Los_Angeles)" from
/// Claude Code, "You've hit your usage limit ... try again at Dec 9th, 2026
/// 11:26 PM" from Codex.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UsageLimit {
    /// Biorouter's own name for the limit, never the vendor's words.
    limit: &'static str,
    /// When it resets: Biorouter's verb around the vendor's time, kept only
    /// when that time reads as one ([`reset_time`]).
    resets: Option<String>,
}

impl UsageLimit {
    /// The plan limit `text` reports, or `None` when it reports none.
    fn read(text: &str) -> Option<Self> {
        // ASCII lowering keeps every byte where it was, so an offset found in
        // `lower` is an offset in `text`.
        let lower = text.to_ascii_lowercase();
        for (at, word) in lower.match_indices(" limit") {
            let before = lower.get(..at).unwrap_or_default();
            let qualifier = before
                .rsplit(char::is_whitespace)
                .next()
                .unwrap_or_default()
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            let limit = match qualifier {
                "usage" => "usage limit",
                "weekly" => "weekly limit",
                "daily" => "daily limit",
                "monthly" => "monthly limit",
                "session" => "session limit",
                "5-hour" | "five-hour" => "5-hour limit",
                _ => continue,
            };
            let after = lower.get(at + word.len()..).unwrap_or_default();
            let reported = before.contains("hit your")
                || before.contains("reached your")
                || after.starts_with(" reached")
                || after.starts_with(" has been reached")
                || after.starts_with(" was reached");
            if !reported {
                continue;
            }
            return Some(Self {
                limit,
                resets: text.get(at..).and_then(reset_time),
            });
        }
        None
    }

    fn fix(&self, display: &str) -> String {
        match &self.resets {
            Some(resets) => format!("{display}'s {} {resets}. Check again then.", self.limit),
            None => format!(
                "{display}'s {} is reached. Check again once it resets.",
                self.limit
            ),
        }
    }
}

/// When a usage limit resets, read from the text after the limit's name:
/// "resets Dec 10 at 8am (America/Los_Angeles)", "resets at Dec 9th, 2026
/// 11:26 PM". The vendor's time is kept only when it reads as one: short,
/// with a digit, in the characters a date and a time zone use, and with no
/// word long enough to be a key, so nothing else in an error can ride along.
fn reset_time(rest: &str) -> Option<String> {
    const MARKERS: [(&str, &str); 6] = [
        ("resets at ", "resets at"),
        ("resets ", "resets"),
        ("reset at ", "resets at"),
        ("try again at ", "resets at"),
        ("try again after ", "resets after"),
        ("try again in ", "resets in"),
    ];
    let lower = rest.to_ascii_lowercase();
    let (start, verb) = MARKERS
        .iter()
        .filter_map(|(marker, verb)| lower.find(marker).map(|at| (at, at + marker.len(), *verb)))
        .min_by_key(|(at, ..)| *at)
        .map(|(_, start, verb)| (start, verb))?;
    let value = rest.get(start..)?;
    let end = value
        .find(['\n', '|', ';', '·', '∙'])
        .into_iter()
        .chain(value.find(". "))
        .min()
        .unwrap_or(value.len());
    let time = value.get(..end)?.trim().trim_end_matches('.').trim();
    let reads_as_a_time = !time.is_empty()
        && time.len() <= 64
        && time.chars().any(|c| c.is_ascii_digit())
        && time
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " ,:/()_+-".contains(c))
        && time.split_whitespace().all(|word| word.len() <= 24);
    reads_as_a_time.then(|| format!("{verb} {time}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Failed,
    Stopped,
}

/// Runs a check's steps in order: each with its own timeout, the rest Skipped
/// after one fails or the check is stopped.
struct Runner {
    names: &'static [&'static str],
    display: String,
    place: Place,
    steps: Vec<StepResult>,
    fix: Option<String>,
    cancel: CancellationToken,
    progress: ProgressSink,
    ended: Option<Ended>,
}

impl Runner {
    fn new(
        names: &'static [&'static str],
        display: &str,
        place: Place,
        cancel: CancellationToken,
        progress: ProgressSink,
    ) -> Self {
        Self {
            names,
            display: display.to_string(),
            place,
            steps: Vec::new(),
            fix: None,
            cancel,
            progress,
            ended: None,
        }
    }

    fn stop(&mut self) {
        self.ended.get_or_insert(Ended::Stopped);
    }

    async fn step<T, F>(&mut self, name: &'static str, timeout: Duration, work: F) -> Option<T>
    where
        F: Future<Output = Answer<T>>,
    {
        if self.ended.is_some() {
            return None;
        }
        if self.cancel.is_cancelled() {
            self.stop();
            return None;
        }
        (self.progress)(Progress::Started(name));
        let started = Instant::now();
        let cancel = self.cancel.clone();
        let answer = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            answer = tokio::time::timeout(timeout, work) => Some(answer),
        };
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (mut result, value, fix) = match answer {
            None => {
                self.stop();
                return None;
            }
            Some(Err(_)) => {
                self.ended = Some(Ended::Failed);
                let mut result = StepResult::new(
                    name,
                    Outcome::Failed,
                    &format!("No answer within {} seconds.", timeout.as_secs()),
                    elapsed_ms,
                );
                result.class = Some(ProviderErrorKind::Network.wire_code().to_string());
                let fix = format!(
                    "{} did not answer in time. Check again; if it keeps happening, check {} and \
                     your network.",
                    self.display,
                    self.place.settings(&self.display)
                );
                (result, None, Some(fix))
            }
            Some(Ok(Ok(passed))) => (
                StepResult::new(name, passed.outcome, &passed.sentence, elapsed_ms),
                Some(passed.value),
                passed.fix,
            ),
            Some(Ok(Err(failed))) => {
                self.ended = Some(Ended::Failed);
                let mut result =
                    StepResult::new(name, Outcome::Failed, &failed.sentence, elapsed_ms);
                result.class = failed.class.map(|class| class.wire_code().to_string());
                (result, None, failed.fix)
            }
        };
        if result.outcome != Outcome::Passed && self.fix.is_none() {
            self.fix = fix;
        }
        result.name = name.to_string();
        self.steps.push(result.clone());
        (self.progress)(Progress::Finished(result));
        value
    }

    fn skip(&mut self, name: &'static str, sentence: &str) {
        if self.ended.is_some() {
            return;
        }
        let result = StepResult::new(name, Outcome::Skipped, sentence, 0);
        self.steps.push(result.clone());
        (self.progress)(Progress::Finished(result));
    }

    fn finish(
        mut self,
        target: CheckTarget,
        model: Option<String>,
        started_at: DateTime<Utc>,
    ) -> ModelCheck {
        let stopped = self.ended == Some(Ended::Stopped);
        let reason = if stopped {
            "Stopped before this step."
        } else {
            "Not run: an earlier step failed."
        };
        for name in self.names {
            if !self.steps.iter().any(|step| step.name == *name) {
                self.steps
                    .push(StepResult::new(name, Outcome::Skipped, reason, 0));
            }
        }
        let order = |step: &StepResult| {
            self.names
                .iter()
                .position(|name| *name == step.name)
                .unwrap_or(usize::MAX)
        };
        self.steps.sort_by_key(order);
        let has = |outcome: Outcome| self.steps.iter().any(|step| step.outcome == outcome);
        let outcome = if stopped {
            Outcome::Skipped
        } else if has(Outcome::Failed) {
            Outcome::Failed
        } else if has(Outcome::Warning) {
            Outcome::Warning
        } else if has(Outcome::Passed) {
            Outcome::Passed
        } else {
            Outcome::Skipped
        };
        ModelCheck {
            target,
            model,
            outcome,
            steps: self.steps,
            fix: if stopped { None } else { self.fix },
            started_at,
            checked_at: Utc::now(),
        }
    }
}

const API_STEPS: &[&str] = &["Built", "Credentials", "Reply", "Tool call"];
const AGENT_STEPS: &[&str] = &["Installed", "Signed in", "Reply", "Tool call"];
const OLLAMA_STEPS: &[&str] = &["Ready", "Reply", "Tool call"];
const LLAMA_STEPS: &[&str] = &["Downloaded", "Warm-up", "Reply", "Tool call"];
const DECISION_STEPS: &[&str] = &["Decide"];
/// A decision model that reads images is asked about a test image too.
const DECISION_IMAGE_STEPS: &[&str] = &["Decide", "Image"];
const SPEECH_STEPS: &[&str] = &["Installed", "Self-test"];

/// The steps a check of `target` runs, in order.
pub fn step_names(target: &CheckTarget) -> &'static [&'static str] {
    match (target.kind, target.provider.as_str()) {
        (TargetKind::Chat, "ollama") => OLLAMA_STEPS,
        (TargetKind::Chat, "llamacpp") => LLAMA_STEPS,
        (TargetKind::Chat, _) => API_STEPS,
        (TargetKind::CodingAgent, _) => AGENT_STEPS,
        (TargetKind::Decision, _) if reads_images(target) => DECISION_IMAGE_STEPS,
        (TargetKind::Decision, _) => DECISION_STEPS,
        (TargetKind::Speech, _) => SPEECH_STEPS,
    }
}

async fn reply_answer(provider: &dyn Provider, display: &str, place: Place) -> Answer<()> {
    let config = provider
        .get_model_config()
        .with_max_tokens(Some(REPLY_MAX_TOKENS));
    match provider
        .complete_with_model(
            &config,
            CHECK_SYSTEM,
            &[Message::user().with_text(REPLY_PROMPT)],
            &[],
        )
        .await
    {
        Ok((message, _)) if !message.as_concat_text().trim().is_empty() => pass("It answered.", ()),
        Ok(_) => fail(
            "It answered with no text.",
            Some(ProviderErrorKind::Other),
            Some(format!(
                "{display} answered with no text. Check the model chosen with {}.",
                place.settings(display)
            )),
        ),
        Err(error) => provider_failure(&error, display, place),
    }
}

fn called_the_tool(message: &Message) -> bool {
    message.content.iter().any(|content| {
        matches!(content, MessageContent::ToolRequest(request)
            if request.tool_call.as_ref().is_ok_and(|call| call.name == CHECK_TOOL))
    })
}

async fn tool_call_answer(provider: &dyn Provider, display: &str, place: Place) -> Answer<()> {
    let config = provider
        .get_model_config()
        .with_max_tokens(Some(TOOL_MAX_TOKENS));
    let tool = crate::providers::provider_test::create_sample_weather_tool();
    let no_tool_fix = Some(format!(
        "{display} may not use tools in a chat. Choose a model that calls tools for agent work."
    ));
    match provider
        .complete_with_model(
            &config,
            CHECK_SYSTEM,
            &[Message::user().with_text(TOOL_PROMPT)],
            std::slice::from_ref(&tool),
        )
        .await
    {
        Ok((message, _)) if called_the_tool(&message) => pass("It called a tool when asked.", ()),
        Ok(_) => warn(NO_TOOL_CALL, no_tool_fix, ()),
        // A model that refuses a request offering tools answers, but cannot
        // call one: Limited, never Needs attention.
        Err(error) if error.kind() == ProviderErrorKind::InvalidRequest => {
            warn(NO_TOOL_CALL, no_tool_fix, ())
        }
        Err(error) => provider_failure(&error, display, place),
    }
}

async fn credentials_answer(provider: &dyn Provider, display: &str, place: Place) -> Answer<()> {
    match candidate(provider, CREDENTIALS_TIMEOUT).await {
        Candidate::Accepted => pass("The provider did not reject the credentials.", ()),
        // The provider's own message is never copied: it can echo the key.
        Candidate::Rejected { class, .. } | Candidate::Unreachable { class } => fail(
            class_sentence(class),
            Some(class),
            Some(class_fix(class, display, place)),
        ),
    }
}

async fn reply_and_tool_call(run: &mut Runner, provider: &dyn Provider, timeout: Duration) {
    let (display, place) = (run.display.clone(), run.place);
    run.step("Reply", timeout, reply_answer(provider, &display, place))
        .await;
    run.step(
        "Tool call",
        timeout,
        tool_call_answer(provider, &display, place),
    )
    .await;
}

/// An API chat provider: Built, Credentials, Reply, Tool call. `build` is
/// [`build_for_check`] in the daemon and a fake in tests.
async fn api_chat<B>(run: &mut Runner, build: B)
where
    B: Future<Output = anyhow::Result<Arc<dyn Provider>>>,
{
    let display = run.display.clone();
    let place = run.place;
    let settings = place.settings(&display);
    let Some(provider) = run
        .step("Built", BUILT_TIMEOUT, async {
            match build.await {
                Ok(provider) => pass("Biorouter set it up from its saved settings.", provider),
                Err(_) => fail(
                    "Biorouter could not set it up from its saved settings.",
                    Some(ProviderErrorKind::InvalidRequest),
                    Some(format!("Check its settings with {settings}.")),
                ),
            }
        })
        .await
    else {
        return;
    };
    run.step(
        "Credentials",
        CREDENTIALS_TIMEOUT + Duration::from_secs(1),
        credentials_answer(provider.as_ref(), &display, place),
    )
    .await;
    reply_and_tool_call(run, provider.as_ref(), REQUEST_TIMEOUT).await;
}

async fn ollama(run: &mut Runner, target: &CheckTarget, model: Option<&str>) {
    let Some(provider) = run
        .step("Ready", Duration::from_secs(30), async {
            let Some(model) = model else {
                return fail(
                    "No model is chosen.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some("Choose an Ollama model in Models > Chat models.".to_string()),
                );
            };
            let Ok(Built::Ollama(ollama)) = build_for_check(target, Some(model)).await else {
                return fail(
                    "Biorouter could not set up Ollama from its saved settings.",
                    Some(ProviderErrorKind::InvalidRequest),
                    Some("Check Ollama's address with Set up… (Models > Chat models).".to_string()),
                );
            };
            // The readiness answer's own error text names the host, so only its
            // fields are read here.
            let ready = ollama.readiness(Some(model)).await;
            match ready.error {
                None => pass(
                    "Ollama is running and has the model.",
                    ollama as Arc<dyn Provider>,
                ),
                Some(_) if !ready.reachable => fail(
                    "Ollama is not running, or cannot be reached.",
                    Some(ProviderErrorKind::Network),
                    Some(
                        "Start Ollama, then check again. If it runs on another computer, check \
                         its address with Set up…."
                            .to_string(),
                    ),
                ),
                Some(_) if ready.model_available == Some(false) => fail(
                    "The model is not downloaded in Ollama.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some("Download it with `ollama pull`, then check again.".to_string()),
                ),
                Some(_) if ready.supports_tools == Some(false) => fail(
                    "This model does not support tool calls, which Biorouter needs.",
                    Some(ProviderErrorKind::InvalidRequest),
                    Some(
                        "Choose an Ollama model that supports tools in Models > Chat models."
                            .to_string(),
                    ),
                ),
                Some(_) => fail(
                    "Ollama did not pass its readiness check.",
                    Some(ProviderErrorKind::Other),
                    Some("Check that Ollama is running, then check again.".to_string()),
                ),
            }
        })
        .await
    else {
        return;
    };
    reply_and_tool_call(run, provider.as_ref(), REQUEST_TIMEOUT).await;
}

/// Wait while `is_busy` says a chat holds the local server, reporting
/// [`WAITING_FOR_CHAT`] until it does not. `false` when stopped first. The
/// request that follows still queues behind the server's own lease, so a chat
/// that takes the server again in between only makes the check wait longer.
async fn wait_for_lease<B, F>(
    is_busy: B,
    progress: &ProgressSink,
    cancel: &CancellationToken,
) -> bool
where
    B: Fn() -> F,
    F: Future<Output = bool>,
{
    let mut said = false;
    loop {
        if !is_busy().await {
            if said {
                progress(Progress::Waiting(None));
            }
            return true;
        }
        if !said {
            progress(Progress::Waiting(Some(WAITING_FOR_CHAT)));
            said = true;
        }
        tokio::select! {
            _ = cancel.cancelled() => return false,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
    }
}

async fn llama(run: &mut Runner, target: &CheckTarget, model: Option<&str>) {
    let Some(name) = run
        .step("Downloaded", BUILT_TIMEOUT, async {
            let Some(model) = model else {
                return fail(
                    "No model is chosen.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some("Choose a Llama Server model in Models > Chat models.".to_string()),
                );
            };
            let Ok((name, source)) = crate::providers::llamacpp::resolve_chat_model_source(model)
            else {
                return fail(
                    "Biorouter does not know this model.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some(
                        "Choose a model from the Llama Server list in Models > Chat models."
                            .to_string(),
                    ),
                );
            };
            match crate::providers::llamacpp_sidecar::model_source_cache_status(&source) {
                crate::providers::llamacpp_sidecar::ModelCacheStatus::Downloaded => {
                    pass("Downloaded.", name)
                }
                _ => fail(
                    "Not downloaded.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some(
                        "Download it from its row in Models > Chat models, then check again."
                            .to_string(),
                    ),
                ),
            }
        })
        .await
    else {
        return;
    };
    let progress = run.progress.clone();
    let cancel = run.cancel.clone();
    let busy = || async {
        crate::providers::llamacpp_sidecar::global()
            .is_answering()
            .await
    };
    if !wait_for_lease(busy, &progress, &cancel).await {
        run.stop();
        return;
    }
    let display = run.display.clone();
    let place = run.place;
    let Some(provider) = run
        .step("Warm-up", WARM_UP_TIMEOUT, async {
            let Ok(Built::Llama(llama)) = build_for_check(target, Some(&name)).await else {
                return fail(
                    "Biorouter could not start Llama Server for this model.",
                    Some(ProviderErrorKind::Other),
                    Some(
                        "Check Llama Server in Models > Chat models, then check again.".to_string(),
                    ),
                );
            };
            match llama
                .complete_without_thinking(
                    &llama.get_model_config(),
                    WARM_UP_SYSTEM,
                    &[Message::user().with_text(WARM_UP_PROMPT)],
                    &[],
                )
                .await
            {
                Ok((message, _)) if !message.as_concat_text().trim().is_empty() => {
                    crate::providers::llamacpp_sidecar::global()
                        .mark_warmed(&name)
                        .await;
                    pass("It loaded and answered.", llama as Arc<dyn Provider>)
                }
                Ok(_) => fail(
                    "It loaded, but answered with no text.",
                    Some(ProviderErrorKind::Other),
                    Some(
                        "Check Llama Server in Models > Chat models, then check again.".to_string(),
                    ),
                ),
                Err(error) => provider_failure(&error, &display, place),
            }
        })
        .await
    else {
        return;
    };
    reply_and_tool_call(run, provider.as_ref(), REQUEST_TIMEOUT).await;
}

async fn coding_agent(run: &mut Runner, target: &CheckTarget, model: Option<&str>) {
    let display = run.display.clone();
    let place = run.place;
    let Some(kind) = CodingAgentKind::from_provider_id(target.base_provider()) else {
        run.step::<(), _>("Installed", BUILT_TIMEOUT, async {
            fail(
                "This is not a coding agent.",
                Some(ProviderErrorKind::Other),
                None,
            )
        })
        .await;
        return;
    };
    let install = format!("Install {display}, then check again.");
    let Some(()) = run
        .step("Installed", BUILT_TIMEOUT, async {
            match tokio::task::spawn_blocking(move || discovery::resolve_configured(kind)).await {
                Ok(Some(_)) => pass("Installed.", ()),
                _ => fail(
                    "Not installed, or not on a path Biorouter searches.",
                    Some(ProviderErrorKind::Other),
                    Some(install.clone()),
                ),
            }
        })
        .await
    else {
        return;
    };
    let login = kind.login_command();
    let Some(()) = run
        .step("Signed in", CREDENTIALS_TIMEOUT, async {
            match discovery::probe(kind).await.auth {
                AuthState::SignedInSubscription { .. } => pass("Signed in.", ()),
                AuthState::SignedInWithApiKey => warn(
                    "Signed in with an API key, so use is billed per token.",
                    Some(format!(
                        "To use your subscription instead, run `{login}` in a terminal and sign \
                         in to it."
                    )),
                    (),
                ),
                AuthState::SignedOut => fail(
                    "Installed but signed out.",
                    Some(ProviderErrorKind::Auth),
                    Some(format!(
                        "{display} is installed but signed out. Run `{login}` in a terminal."
                    )),
                ),
                AuthState::NotInstalled => fail(
                    "Not installed, or not on a path Biorouter searches.",
                    Some(ProviderErrorKind::Other),
                    Some(install.clone()),
                ),
                AuthState::Indeterminate { .. } => {
                    warn("Could not tell whether it is signed in.", None, ())
                }
            }
        })
        .await
    else {
        return;
    };
    run.step("Reply", CODING_AGENT_TIMEOUT, async {
        match build_for_check(target, model).await {
            Ok(built) => reply_answer(built.provider().as_ref(), &display, place).await,
            Err(_) => fail(
                "Biorouter could not start it from its saved settings.",
                Some(ProviderErrorKind::InvalidRequest),
                Some(format!(
                    "Check its settings with {}.",
                    place.settings(&display)
                )),
            ),
        }
    })
    .await;
    run.skip(
        "Tool call",
        "Tools reach a coding agent through Biorouter's bridge, which is tested on its own.",
    );
}

/// Whether a decision target reads images: a local Clef model with its
/// projector.
fn reads_images(target: &CheckTarget) -> bool {
    target.provider == crate::providers::decision::LLAMACPP_DECISION_PROVIDER
        && target
            .model
            .as_deref()
            .and_then(crate::providers::llamacpp::decision_catalog_entry)
            .is_some_and(|entry| entry.projector.is_some())
}

/// A local Clef model's step bounds (warm, first call), each its service
/// deadline plus half a minute: a cold Clef 27B loads for minutes before it
/// answers, which the 60 s request bound would call a failure.
fn local_decision_timeouts(target: &CheckTarget) -> Option<(Duration, Duration)> {
    if target.provider != crate::providers::decision::LLAMACPP_DECISION_PROVIDER {
        return None;
    }
    let entry = crate::providers::llamacpp::decision_catalog_entry(target.model.as_deref()?)?;
    let margin = Duration::from_secs(30);
    Some((
        Duration::from_secs(entry.call_timeout_secs) + margin,
        Duration::from_secs(entry.first_call_timeout_secs) + margin,
    ))
}

/// The Image step's test picture: a 32 by 32 square of solid red, compiled
/// into the binary, so the check reads no file and fetches nothing.
const CHECK_IMAGE_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x20, 0x08, 0x02, 0x00, 0x00, 0x00, 0xfc, 0x18, 0xed,
    0xa3, 0x00, 0x00, 0x00, 0x2a, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xb8, 0x23, 0x27, 0x47,
    0x53, 0xc4, 0x30, 0x6a, 0xc1, 0xa8, 0x05, 0xa3, 0x16, 0x8c, 0x5a, 0x30, 0x6a, 0xc1, 0xa8, 0x05,
    0xa3, 0x16, 0x8c, 0x5a, 0x30, 0x6a, 0xc1, 0xa8, 0x05, 0xa3, 0x16, 0x0c, 0x15, 0x0b, 0x00, 0x92,
    0x36, 0x60, 0x3d, 0xf4, 0x3f, 0xfd, 0x0b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

fn check_image_request() -> crate::decision::types::DecisionRequest {
    use base64::Engine as _;
    let mut questions = indexmap::IndexMap::new();
    questions.insert(
        "red".to_string(),
        crate::decision::types::Question {
            instructions: "Is the attached image mostly red?".to_string(),
            kind: crate::decision::types::DecisionKind::Binary {},
            threshold: None,
        },
    );
    crate::decision::types::DecisionRequest {
        images: vec![format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(CHECK_IMAGE_PNG)
        )],
        questions,
        context: crate::decision::types::DecisionContext::Text("A picture to look at.".to_string()),
    }
}

fn check_decision_request() -> crate::decision::types::DecisionRequest {
    let mut questions = indexmap::IndexMap::new();
    questions.insert(
        "check".to_string(),
        crate::decision::types::Question {
            instructions: "Is this text a greeting?".to_string(),
            kind: crate::decision::types::DecisionKind::Binary {},
            threshold: None,
        },
    );
    crate::decision::types::DecisionRequest {
        images: Vec::new(),
        questions,
        context: crate::decision::types::DecisionContext::Text(
            "Hello, how are you today?".to_string(),
        ),
    }
}

fn decision_failure(error: &crate::decision::DecisionError, display: &str) -> Answer<()> {
    use crate::decision::DecisionError;
    let place = Place::Decision;
    let class = match error {
        DecisionError::Timeout { .. } => ProviderErrorKind::Network,
        DecisionError::NoModel(_) => ProviderErrorKind::ModelUnavailable,
        DecisionError::Refused(_) => ProviderErrorKind::Policy,
        DecisionError::Backend { status, .. } => match status {
            Some(401 | 403) => ProviderErrorKind::Auth,
            Some(429) => ProviderErrorKind::RateLimit,
            Some(500..=599) | None => ProviderErrorKind::Server,
            Some(404) => ProviderErrorKind::ModelUnavailable,
            Some(_) => ProviderErrorKind::Other,
        },
        DecisionError::Malformed { .. } => {
            return fail(
                "It answered, but Biorouter could not read the answer.",
                Some(ProviderErrorKind::Other),
                Some(format!(
                    "{display} gave an answer Biorouter could not read. Check again; if it \
                     keeps happening, reinstall it in Models > Decision models."
                )),
            );
        }
        DecisionError::Invalid(_)
        | DecisionError::Unsupported(_)
        | DecisionError::TooLarge { .. } => ProviderErrorKind::InvalidRequest,
    };
    let sentence = match class {
        ProviderErrorKind::ModelUnavailable => {
            "This decision model is not installed, or cannot be reached."
        }
        ProviderErrorKind::Policy => "A privacy rule refused this decision model.",
        other => class_sentence(other),
    };
    fail(
        sentence,
        Some(class),
        Some(class_fix(class, display, place)),
    )
}

async fn decision(run: &mut Runner, target: &CheckTarget) {
    let display = run.display.clone();
    let model = target.model.clone().unwrap_or_default();
    let reference = crate::decision::types::DecisionModelRef::new(&target.provider, &model);
    let local = local_decision_timeouts(target);
    let decide_timeout = local.map_or(REQUEST_TIMEOUT, |(_, first)| first);
    let image_timeout = local.map_or(REQUEST_TIMEOUT, |(warm, _)| warm);
    run.step("Decide", decide_timeout, async {
        let request = check_decision_request();
        match crate::decision::service::global()
            .decide(None, Some(&reference), &request)
            .await
        {
            Ok(decisions) if !decisions.is_empty() => pass("It answered a test decision.", ()),
            Ok(_) => fail(
                "It returned no decision.",
                Some(ProviderErrorKind::Other),
                Some(format!(
                    "{display} returned no decision. Check it in Models > Decision models."
                )),
            ),
            Err(error) => decision_failure(&error, &display),
        }
    })
    .await;
    if !reads_images(target) {
        return;
    }
    run.step("Image", image_timeout, async {
        let request = check_image_request();
        match crate::decision::service::global()
            .decide(None, Some(&reference), &request)
            .await
        {
            Ok(decisions) => match decisions.first().map(|decision| &decision.answer) {
                Some(crate::decision::types::Answer::Binary { value: true }) => {
                    pass("It answered a question about a test image.", ())
                }
                Some(_) => warn(
                    "It reads text, but did not seem to see the image.",
                    Some(format!(
                        "{display} answered the image question wrongly. Use Download again in \
                         Models > Decision models to replace its files."
                    )),
                    (),
                ),
                None => fail(
                    "It returned no decision.",
                    Some(ProviderErrorKind::Other),
                    Some(format!(
                        "{display} returned no decision. Check it in Models > Decision models."
                    )),
                ),
            },
            Err(error) => decision_failure(&error, &display),
        }
    })
    .await;
}

async fn speech(run: &mut Runner, target: &CheckTarget) {
    let display = run.display.clone();
    let id = target.model.clone().unwrap_or_default();
    let entry = crate::dictation::catalog::CATALOG
        .speech_models()
        .find(|entry| entry.id == id);
    let Some(()) = run
        .step("Installed", SPEECH_TIMEOUT, async {
            let Some(entry) = entry else {
                return fail(
                    "Biorouter does not know this speech model.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some("Choose a speech model in Models > Speech models.".to_string()),
                );
            };
            let found = tokio::task::spawn_blocking(move || {
                crate::dictation::paths::find(&crate::dictation::paths::Roots::current(), entry)
                    .is_some()
            })
            .await;
            match found {
                Ok(true) => pass("Installed and verified.", ()),
                _ => fail(
                    "Not installed, or the file does not match its pinned hash.",
                    Some(ProviderErrorKind::ModelUnavailable),
                    Some(format!(
                        "Install {display} in Models > Speech models, then check again."
                    )),
                ),
            }
        })
        .await
    else {
        return;
    };
    run.step("Self-test", SPEECH_TIMEOUT, async {
        match crate::dictation::service::service().bench(Some(&id)).await {
            Ok(_) => pass("The speech engine ran it on a test clip.", ()),
            Err(_) => fail(
                "The speech engine could not run it.",
                Some(ProviderErrorKind::Other),
                Some(format!(
                    "Reinstall {display} in Models > Speech models, then check again."
                )),
            ),
        }
    })
    .await;
}

/// The display name and model a check of `target` uses.
struct Subject {
    display: String,
    model: Option<String>,
}

impl Subject {
    async fn resolve(target: &CheckTarget) -> Self {
        match target.kind {
            TargetKind::Chat | TargetKind::CodingAgent => {
                let metadata = crate::providers::providers()
                    .await
                    .into_iter()
                    .map(|(metadata, _)| metadata)
                    .find(|metadata| metadata.name == target.provider);
                let display = metadata
                    .as_ref()
                    .map_or_else(|| target.provider.clone(), |m| m.display_name.clone());
                let model =
                    resolve_chat_model(target, metadata.as_ref().map(|m| m.default_model.as_str()));
                Self { display, model }
            }
            TargetKind::Decision => {
                let model = target.model.clone().unwrap_or_default();
                let entries = tokio::time::timeout(
                    Duration::from_secs(5),
                    crate::decision::service::global().models(),
                )
                .await
                .unwrap_or_default();
                let display = entries
                    .iter()
                    .find(|entry| entry.provider == target.provider && entry.model == model)
                    .map_or_else(|| model.clone(), |entry| entry.display_name.clone());
                Self {
                    display,
                    model: Some(model),
                }
            }
            TargetKind::Speech => {
                let id = target.model.clone().unwrap_or_default();
                let display = crate::dictation::catalog::CATALOG
                    .speech_models()
                    .find(|entry| entry.id == id)
                    .map_or_else(|| id.clone(), |entry| entry.display_name.to_string());
                Self {
                    display,
                    model: Some(id),
                }
            }
        }
    }
}

/// The checker the daemon and the CLI run.
pub struct LiveChecker;

#[async_trait]
impl Checker for LiveChecker {
    async fn check(
        &self,
        target: &CheckTarget,
        cancel: CancellationToken,
        progress: ProgressSink,
    ) -> ModelCheck {
        let started_at = Utc::now();
        let subject = Subject::resolve(target).await;
        let mut run = Runner::new(
            step_names(target),
            &subject.display,
            Place::for_target(target),
            cancel,
            progress,
        );
        let model = subject.model.as_deref();
        match (target.kind, target.provider.as_str()) {
            (TargetKind::Chat, "ollama") => ollama(&mut run, target, model).await,
            (TargetKind::Chat, "llamacpp") => llama(&mut run, target, model).await,
            (TargetKind::Chat, _) => {
                api_chat(&mut run, async {
                    build_for_check(target, model)
                        .await
                        .map(|built| built.provider())
                })
                .await
            }
            (TargetKind::CodingAgent, _) => coding_agent(&mut run, target, model).await,
            (TargetKind::Decision, _) => decision(&mut run, target).await,
            (TargetKind::Speech, _) => speech(&mut run, target).await,
        }
        run.finish(target.clone(), subject.model, started_at)
    }

    async fn reads(&self) -> Reads {
        let map = Arc::new(KeyMap::load().await);
        Arc::new(move |target: &CheckTarget, name: &str| map.reads(target, name))
    }
}

/// Where a Llama Server stands, for Check all's left-out rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalLoad {
    /// The chat model the server has loaded and serves now.
    pub loaded_model: Option<String>,
    /// A chat's request holds the server.
    pub answering: bool,
}

impl LocalLoad {
    pub async fn current() -> Self {
        let sidecar = crate::providers::llamacpp_sidecar::global();
        let status = sidecar.status().await;
        let ready = status.state == crate::providers::llamacpp_sidecar::SidecarState::Ready;
        Self {
            loaded_model: status.model.filter(|_| ready),
            answering: sidecar.is_answering().await,
        }
    }
}

/// Why Check all leaves `target` out, or `None` to check it: a Llama Server
/// model that is not loaded (loading it would stop whatever runs now), or one
/// a chat is using. A row's own check runs either way. Ollama reports no
/// request in flight, so its models are always checked.
pub fn left_out_of_check_all(
    target: &CheckTarget,
    model: Option<&str>,
    llama: &LocalLoad,
) -> Option<&'static str> {
    if target.kind != TargetKind::Chat || target.provider != "llamacpp" {
        return None;
    }
    let name = crate::providers::llamacpp::chat_model_name;
    let loaded = match (model, llama.loaded_model.as_deref()) {
        (Some(model), Some(loaded)) => name(model) == name(loaded),
        _ => false,
    };
    if !loaded {
        return Some(NOT_LOADED);
    }
    llama.answering.then_some(IN_USE)
}

/// Where one target stands within a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetPhase {
    /// Waiting for one of the four places.
    Queued,
    /// Waiting for a chat's reply to finish on a local server.
    Waiting,
    Running,
    Done,
    /// This job stopped waiting on it, or it was stopped.
    Stopped,
}

/// One target of a job, as a caller sees it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TargetProgress {
    pub target: CheckTarget,
    pub phase: TargetPhase,
    /// The step running now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// A line about the wait, or about the result: [`WAITING_FOR_CHAT`] or
    /// [`SETTINGS_CHANGED`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The steps finished so far.
    #[serde(default)]
    pub steps: Vec<StepResult>,
    /// The result, once the check ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ModelCheck>,
}

/// A job, as a caller sees it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CheckJobView {
    pub id: String,
    /// Every target ended, or the job was stopped.
    pub done: bool,
    pub stopped: bool,
    pub started_at: DateTime<Utc>,
    pub targets: Vec<TargetProgress>,
}

struct TargetLive {
    phase: TargetPhase,
    step: Option<String>,
    note: Option<String>,
    steps: Vec<StepResult>,
    result: Option<ModelCheck>,
    waiters: usize,
    finished: bool,
}

struct TargetRun {
    target: CheckTarget,
    cancel: CancellationToken,
    live: Mutex<TargetLive>,
    done: Notify,
}

impl TargetRun {
    fn new(target: CheckTarget) -> Self {
        Self {
            target,
            cancel: CancellationToken::new(),
            live: Mutex::new(TargetLive {
                phase: TargetPhase::Queued,
                step: None,
                note: None,
                steps: Vec::new(),
                result: None,
                waiters: 1,
                finished: false,
            }),
            done: Notify::new(),
        }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, TargetLive> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn on_progress(&self, progress: Progress) {
        let mut live = self.live();
        match progress {
            Progress::Waiting(Some(note)) => {
                live.phase = TargetPhase::Waiting;
                live.note = Some(note.to_string());
            }
            Progress::Waiting(None) => {
                live.phase = TargetPhase::Running;
                live.note = None;
            }
            Progress::Started(name) => {
                live.phase = TargetPhase::Running;
                live.step = Some(name.to_string());
            }
            Progress::Finished(step) => {
                live.step = None;
                live.steps.push(step);
            }
        }
    }

    fn complete(&self, phase: TargetPhase, result: Option<ModelCheck>, note: Option<String>) {
        {
            let mut live = self.live();
            live.phase = phase;
            live.step = None;
            live.note = note;
            if let Some(result) = &result {
                live.steps = result.steps.clone();
            }
            live.result = result;
            live.finished = true;
        }
        self.done.notify_waiters();
    }

    async fn finished(&self) {
        loop {
            let notified = self.done.notified();
            if self.live().finished {
                return;
            }
            notified.await;
        }
    }

    fn progress(&self, stopped_by_job: bool) -> TargetProgress {
        let live = self.live();
        if stopped_by_job && !live.finished {
            return TargetProgress {
                target: self.target.clone(),
                phase: TargetPhase::Stopped,
                step: None,
                note: None,
                steps: live.steps.clone(),
                result: None,
            };
        }
        TargetProgress {
            target: self.target.clone(),
            phase: live.phase,
            step: live.step.clone(),
            note: live.note.clone(),
            steps: live.steps.clone(),
            result: live.result.clone(),
        }
    }
}

struct Job {
    id: String,
    targets: Vec<Arc<TargetRun>>,
    session_id: Option<String>,
    work_id: String,
    stopped: bool,
    started_at: DateTime<Utc>,
}

impl Job {
    fn done(&self) -> bool {
        self.stopped || self.targets.iter().all(|run| run.live().finished)
    }

    fn view(&self) -> CheckJobView {
        CheckJobView {
            id: self.id.clone(),
            done: self.done(),
            stopped: self.stopped,
            started_at: self.started_at,
            targets: self
                .targets
                .iter()
                .map(|run| run.progress(self.stopped))
                .collect(),
        }
    }
}

#[derive(Default)]
struct JobsState {
    jobs: VecDeque<Job>,
    running: HashMap<String, Arc<TargetRun>>,
}

/// What a route needs to decide who may see or stop a job.
#[derive(Debug, Clone)]
pub struct JobInfo {
    pub session_id: Option<String>,
    pub targets: Vec<CheckTarget>,
}

/// How many finished jobs are kept for their callers to read.
const KEPT_JOBS: usize = 64;

/// The check jobs of one process.
pub struct CheckJobs {
    checker: Arc<dyn Checker>,
    store: Store,
    permits: Arc<Semaphore>,
    state: Mutex<JobsState>,
    next: AtomicU64,
}

impl CheckJobs {
    pub fn new(checker: Arc<dyn Checker>, store: Store) -> Arc<Self> {
        Arc::new(Self {
            checker,
            store,
            permits: Arc::new(Semaphore::new(MAX_RUNNING_TARGETS)),
            state: Mutex::new(JobsState::default()),
            next: AtomicU64::new(1),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, JobsState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start checking `targets`. A target already being checked is joined, not
    /// checked twice. `session_id` is the chat that asked, if one did: the job
    /// is listed under it in `GET /active_work`, and that chat's Stop ends it.
    pub fn start(
        self: &Arc<Self>,
        targets: Vec<CheckTarget>,
        session_id: Option<String>,
    ) -> String {
        let id = format!("job-{}", self.next.fetch_add(1, Ordering::SeqCst));
        let mut seen = std::collections::HashSet::new();
        let targets: Vec<CheckTarget> = targets
            .into_iter()
            .filter(|target| seen.insert(target.id()))
            .collect();
        let title = match targets.len() {
            1 => "Checking a model".to_string(),
            count => format!("Checking {count} models"),
        };
        let weak = Arc::downgrade(self);
        let cancel_id = id.clone();
        let work_id = biorouter_mcp::active_work::active_work().register(
            biorouter_mcp::active_work::ActiveWorkKind::ModelCheck,
            title,
            None,
            session_id.clone(),
            Some(Arc::new(move || {
                if let Some(jobs) = weak.upgrade() {
                    jobs.cancel(&cancel_id);
                }
            })),
        );
        let mut runs = Vec::new();
        {
            let mut state = self.state();
            for target in targets {
                let key = target.id();
                if let Some(run) = state.running.get(&key) {
                    run.live().waiters += 1;
                    runs.push(run.clone());
                    continue;
                }
                let run = Arc::new(TargetRun::new(target));
                state.running.insert(key, run.clone());
                runs.push(run.clone());
                self.spawn_target(run);
            }
            while state.jobs.len() >= KEPT_JOBS {
                match state.jobs.iter().position(Job::done) {
                    Some(index) => {
                        state.jobs.remove(index);
                    }
                    None => break,
                }
            }
            state.jobs.push_back(Job {
                id: id.clone(),
                targets: runs.clone(),
                session_id,
                work_id: work_id.clone(),
                stopped: false,
                started_at: Utc::now(),
            });
        }
        tokio::spawn(async move {
            for run in &runs {
                run.finished().await;
            }
            biorouter_mcp::active_work::active_work().deregister(&work_id);
        });
        id
    }

    fn spawn_target(self: &Arc<Self>, run: Arc<TargetRun>) {
        let jobs = self.clone();
        tokio::spawn(async move {
            let permit = tokio::select! {
                biased;
                _ = run.cancel.cancelled() => None,
                permit = jobs.permits.clone().acquire_owned() => permit.ok(),
            };
            let check = match permit {
                None => None,
                Some(permit) => {
                    run.on_progress(Progress::Waiting(None));
                    let sink: ProgressSink = {
                        let run = run.clone();
                        Arc::new(move |progress| run.on_progress(progress))
                    };
                    let check = jobs
                        .checker
                        .check(&run.target, run.cancel.clone(), sink)
                        .await;
                    drop(permit);
                    Some(check)
                }
            };
            jobs.finish_target(&run, check).await;
        });
    }

    async fn finish_target(&self, run: &Arc<TargetRun>, check: Option<ModelCheck>) {
        let (phase, result, note) = match check {
            None => (TargetPhase::Stopped, None, None),
            Some(check) if check.outcome == Outcome::Skipped => {
                (TargetPhase::Stopped, Some(check), None)
            }
            Some(check) => {
                let reads = self.checker.reads().await;
                let target = run.target.clone();
                let store = self.store.clone();
                let kept = check.clone();
                let written = tokio::task::spawn_blocking(move || {
                    store.write_if_fresh(&kept, &|name| reads(&target, name))
                })
                .await
                .unwrap_or(WriteOutcome::SettingsChanged);
                let note = match written {
                    WriteOutcome::Written => {
                        crate::catalog::CatalogEvents::global().publish_models_changed();
                        None
                    }
                    WriteOutcome::SettingsChanged => Some(SETTINGS_CHANGED.to_string()),
                };
                (TargetPhase::Done, Some(check), note)
            }
        };
        {
            let mut state = self.state();
            let key = run.target.id();
            if state
                .running
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, run))
            {
                state.running.remove(&key);
            }
        }
        run.complete(phase, result, note);
    }

    /// Stop `id`'s wait on each of its targets. A target no other job waits on
    /// is cancelled; its unstarted steps become Skipped and nothing is kept.
    pub fn cancel(&self, id: &str) -> Option<CheckJobView> {
        let (view, work_id) = {
            let mut state = self.state();
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            if !job.stopped && !job.done() {
                job.stopped = true;
                for run in &job.targets {
                    let mut live = run.live();
                    if live.finished {
                        continue;
                    }
                    live.waiters = live.waiters.saturating_sub(1);
                    if live.waiters == 0 {
                        run.cancel.cancel();
                    }
                }
            }
            (job.view(), job.work_id.clone())
        };
        biorouter_mcp::active_work::active_work().deregister(&work_id);
        Some(view)
    }

    pub fn view(&self, id: &str) -> Option<CheckJobView> {
        self.state()
            .jobs
            .iter()
            .find(|job| job.id == id)
            .map(Job::view)
    }

    pub fn info(&self, id: &str) -> Option<JobInfo> {
        self.state()
            .jobs
            .iter()
            .find(|job| job.id == id)
            .map(|job| JobInfo {
                session_id: job.session_id.clone(),
                targets: job.targets.iter().map(|run| run.target.clone()).collect(),
            })
    }

    /// Whether a check of `target_id` is running now.
    pub fn checking(&self, target_id: &str) -> bool {
        self.state().running.contains_key(target_id)
    }

    /// Wait until `id` is done.
    pub async fn wait(&self, id: &str) -> Option<CheckJobView> {
        let runs = {
            let state = self.state();
            let job = state.jobs.iter().find(|job| job.id == id)?;
            job.targets.clone()
        };
        for run in &runs {
            loop {
                if self.view(id).is_none_or(|view| view.done) {
                    break;
                }
                tokio::select! {
                    _ = run.finished() => break,
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {}
                }
            }
        }
        self.view(id)
    }
}

/// The process's check jobs, run by [`LiveChecker`] against the default store.
pub fn jobs() -> &'static Arc<CheckJobs> {
    static JOBS: OnceLock<Arc<CheckJobs>> = OnceLock::new();
    JOBS.get_or_init(|| CheckJobs::new(Arc::new(LiveChecker), Store::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::base::{ProviderMetadata, ProviderUsage, Usage};
    use rmcp::model::{CallToolRequestParams, Tool};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// A decision model that reads images is checked on a test image too; the
    /// others answer the one text decision.
    #[test]
    fn a_decision_model_that_reads_images_adds_the_image_step() {
        let clef = CheckTarget::decision("llamacpp_decision", "clef-27b");
        assert_eq!(step_names(&clef), &["Decide", "Image"]);
        let tev = CheckTarget::decision("ollama_decision", "tev1:0.8b");
        assert_eq!(step_names(&tev), &["Decide"]);
        let request = check_image_request();
        assert_eq!(request.images.len(), 1);
        assert!(request.validate().is_ok());
        let (warm, first) = local_decision_timeouts(&clef).expect("a local Clef model");
        assert!(first > warm && warm > REQUEST_TIMEOUT, "{warm:?} {first:?}");
    }

    /// One request a fake provider received.
    #[derive(Debug, Clone)]
    struct Seen {
        prompt: String,
        tools: Vec<String>,
        max_tokens: Option<i32>,
    }

    /// A provider that answers with text, or calls the tool when it is offered
    /// one and `calls_tools` is set; `hang_reply` makes the Reply request never
    /// answer.
    struct Fake {
        calls_tools: bool,
        hang_reply: bool,
        seen: Mutex<Vec<Seen>>,
    }

    impl Fake {
        fn new(calls_tools: bool) -> Arc<Self> {
            Arc::new(Self {
                calls_tools,
                hang_reply: false,
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl Provider for Fake {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "fake"
        }
        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail("fake-model")
        }
        async fn check_credentials(&self) -> Result<(), ProviderError> {
            Ok(())
        }
        async fn complete_with_model(
            &self,
            model_config: &ModelConfig,
            _system: &str,
            messages: &[Message],
            tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            let prompt = messages
                .iter()
                .map(Message::as_concat_text)
                .collect::<Vec<_>>()
                .join("\n");
            self.seen.lock().unwrap().push(Seen {
                prompt: prompt.clone(),
                tools: tools.iter().map(|tool| tool.name.to_string()).collect(),
                max_tokens: model_config.max_tokens,
            });
            if self.hang_reply && prompt == REPLY_PROMPT {
                std::future::pending::<()>().await;
            }
            let usage = ProviderUsage::new("fake-model".into(), Usage::default());
            if self.calls_tools && !tools.is_empty() {
                let call = CallToolRequestParams {
                    task: None,
                    name: CHECK_TOOL.into(),
                    arguments: Some(rmcp::object!({"location": "San Francisco"})),
                    meta: None,
                };
                return Ok((Message::assistant().with_tool_request("1", Ok(call)), usage));
            }
            Ok((Message::assistant().with_text("OK"), usage))
        }
    }

    fn quiet() -> ProgressSink {
        Arc::new(|_| {})
    }

    async fn check_with(provider: Arc<dyn Provider>, cancel: CancellationToken) -> ModelCheck {
        let target = CheckTarget::chat("fake", None);
        let mut run = Runner::new(API_STEPS, "Fake", Place::Chat, cancel, quiet());
        api_chat(&mut run, async { Ok(provider) }).await;
        run.finish(target, Some("fake-model".into()), Utc::now())
    }

    #[tokio::test]
    async fn the_tool_call_step_asks_for_the_tool() {
        let fake = Fake::new(true);
        let check = check_with(fake.clone(), CancellationToken::new()).await;
        assert_eq!(check.outcome, Outcome::Passed, "{check:?}");
        let seen = fake.seen.lock().unwrap().clone();
        let reply = seen
            .iter()
            .find(|s| s.prompt == REPLY_PROMPT)
            .expect("reply");
        assert!(reply.tools.is_empty());
        assert_eq!(reply.max_tokens, Some(REPLY_MAX_TOKENS));
        let tool = seen
            .iter()
            .find(|s| s.prompt == TOOL_PROMPT)
            .expect("tool call");
        assert_eq!(tool.tools, [CHECK_TOOL]);
        assert_eq!(tool.max_tokens, Some(TOOL_MAX_TOKENS));
        let names: Vec<&str> = check.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, API_STEPS);
    }

    #[tokio::test]
    async fn a_text_answer_to_the_tool_request_is_a_warning() {
        let check = check_with(Fake::new(false), CancellationToken::new()).await;
        assert_eq!(check.outcome, Outcome::Warning);
        let tool = check.steps.iter().find(|s| s.name == "Tool call").unwrap();
        assert_eq!(tool.outcome, Outcome::Warning);
        assert_eq!(tool.sentence, NO_TOOL_CALL);
        assert!(check.fix.is_some(), "a warning names its fix");
    }

    #[tokio::test]
    async fn a_warning_reads_as_limited() {
        let check = check_with(Fake::new(false), CancellationToken::new()).await;
        assert_eq!(
            super::super::status::state_for(true, false, Some(&check)),
            super::super::status::RowState::Limited
        );
        let works = check_with(Fake::new(true), CancellationToken::new()).await;
        assert_eq!(
            super::super::status::state_for(true, false, Some(&works)),
            super::super::status::RowState::Works
        );
    }

    #[tokio::test]
    async fn cancel_marks_unstarted_steps_skipped() {
        let fake = Arc::new(Fake {
            calls_tools: true,
            hang_reply: true,
            seen: Mutex::new(Vec::new()),
        });
        let cancel = CancellationToken::new();
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            stopper.cancel();
        });
        let check = check_with(fake, cancel).await;
        assert_eq!(check.outcome, Outcome::Skipped);
        let outcomes: Vec<(String, Outcome)> = check
            .steps
            .iter()
            .map(|s| (s.name.clone(), s.outcome))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("Built".to_string(), Outcome::Passed),
                ("Credentials".to_string(), Outcome::Passed),
                ("Reply".to_string(), Outcome::Skipped),
                ("Tool call".to_string(), Outcome::Skipped),
            ]
        );
        assert!(check.fix.is_none());
    }

    const SEEDED_KEY: &str = "sk-seeded-SECRET-7f3a9c";

    /// OpenAI, pointed at `server`, with the seeded key.
    async fn openai_check(server: &wiremock::MockServer) -> ModelCheck {
        let overrides = HashMap::from([
            ("OPENAI_HOST".to_string(), server.uri()),
            ("OPENAI_API_KEY".to_string(), SEEDED_KEY.to_string()),
            ("BIOROUTER_PROVIDER".to_string(), "openai".to_string()),
            ("BIOROUTER_MODEL".to_string(), "gpt-4o".to_string()),
        ]);
        crate::config::with_config_overrides(overrides, async {
            LiveChecker
                .check(
                    &CheckTarget::chat("openai", None),
                    CancellationToken::new(),
                    quiet(),
                )
                .await
        })
        .await
    }

    fn assert_holds_no_value(check: &ModelCheck, server: &wiremock::MockServer) {
        let text = serde_json::to_string(check).unwrap();
        assert!(!text.contains(SEEDED_KEY), "the key leaked: {text}");
        assert!(!text.contains("SECRET"), "part of the key leaked: {text}");
        let address = server.uri();
        let host = address.trim_start_matches("http://");
        assert!(!text.contains(host), "the address leaked: {text}");
    }

    #[tokio::test]
    async fn a_rejected_key_fails_at_credentials_with_a_fixed_sentence() {
        use wiremock::{matchers::any, Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "error": {
                    "message": format!("Incorrect API key provided: {SEEDED_KEY}"),
                    "type": "invalid_request_error",
                    "code": "invalid_api_key"
                }
            })))
            .mount(&server)
            .await;
        let check = openai_check(&server).await;
        assert_eq!(check.outcome, Outcome::Failed, "{check:?}");
        let credentials = check
            .steps
            .iter()
            .find(|s| s.name == "Credentials")
            .unwrap();
        assert_eq!(credentials.outcome, Outcome::Failed);
        assert_eq!(credentials.sentence, "The key was not accepted.");
        assert_eq!(credentials.class.as_deref(), Some("auth"));
        assert_eq!(
            check.fix.as_deref(),
            Some(
                "OpenAI did not accept the key. Enter it again with Set up… (Models > Chat \
                 models)."
            )
        );
        for step in &check.steps[2..] {
            assert_eq!(step.outcome, Outcome::Skipped);
        }
        assert_holds_no_value(&check, &server);
    }

    #[tokio::test]
    async fn results_never_hold_a_config_value() {
        use wiremock::{matchers::method, Mock, ResponseTemplate};
        // The listing works, every completion fails with a body that echoes the
        // key and the address.
        let server = wiremock::MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": "list",
                "data": [{"id": "gpt-4o", "object": "model", "owned_by": "openai"}]
            })))
            .mount(&server)
            .await;
        let echo = format!("upstream {} refused key {SEEDED_KEY}", server.uri());
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(serde_json::json!({"error": {"message": echo}})),
            )
            .mount(&server)
            .await;
        let check = openai_check(&server).await;
        assert_eq!(check.outcome, Outcome::Failed, "{check:?}");
        assert_holds_no_value(&check, &server);

        // A provider that answers with the key in its text: the step passes, and
        // the text is never copied.
        let server = wiremock::MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": "list", "data": []
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "x", "object": "chat.completion", "created": 0, "model": "gpt-4o",
                "choices": [{"index": 0, "finish_reason": "stop",
                             "message": {"role": "assistant", "content": SEEDED_KEY}}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            })))
            .mount(&server)
            .await;
        let check = openai_check(&server).await;
        let reply = check.steps.iter().find(|s| s.name == "Reply").unwrap();
        assert_eq!(reply.outcome, Outcome::Passed, "{check:?}");
        assert_holds_no_value(&check, &server);
    }

    /// `only_listed_writers_call_changed`: every explicit `changed()` caller
    /// is a local download, delete, install or CLI update, and each is listed
    /// with what it changes. A configuration write needs no call: the observer sees it.
    #[test]
    fn only_listed_writers_call_changed() {
        const LISTED: &[(&str, &str)] = &[
            (
                "biorouter-server/src/routes/llamacpp.rs",
                "a Llama Server model downloaded (ensure) or deleted",
            ),
            (
                "biorouter/src/providers/decision/install.rs",
                "a decision model installed into the Ollama on this computer, from the route or \
                 `biorouter models decision pull`, or a catalog chat model pulled through \
                 `POST /ollama/pull` or a chat's `download_local`",
            ),
            (
                "biorouter-server/src/routes/models_tools/steps.rs",
                "a coding agent CLI or Ollama installed, or a coding agent signed in, after a \
                 chat's step card",
            ),
            (
                "biorouter-server/src/routes/dictation.rs",
                "a speech model installed or deleted",
            ),
            (
                "biorouter-cli/src/commands/models.rs",
                "a Llama Server model pulled or removed with `biorouter models local`",
            ),
            (
                "biorouter/src/providers/coding_agent/update.rs",
                "a coding agent's CLI updated, from the route or the Extension Manager",
            ),
            (
                "biorouter-cli/src/commands/dictation.rs",
                "a speech model installed or removed with `biorouter dictation`",
            ),
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let needle = format!("model_setup::{}(", "changed");
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if name != "target" && !name.starts_with('.') {
                        stack.push(path);
                    }
                    continue;
                }
                if !name.ends_with(".rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                if text.contains(&needle) {
                    let relative = path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    found.push(relative);
                }
            }
        }
        found.sort();
        let mut listed: Vec<String> = LISTED.iter().map(|(file, _)| file.to_string()).collect();
        listed.sort();
        assert_eq!(
            found, listed,
            "a new caller of model_setup::changed needs a line in LISTED saying what it changes"
        );
    }

    #[test]
    fn check_all_leaves_out_a_busy_or_unloaded_local_model() {
        let target = CheckTarget::chat("llamacpp", None);
        let loaded = |model: &str, answering| LocalLoad {
            loaded_model: Some(model.to_string()),
            answering,
        };
        assert_eq!(
            left_out_of_check_all(&target, Some("qwen3.8-27b"), &LocalLoad::default()),
            Some(NOT_LOADED)
        );
        assert_eq!(
            left_out_of_check_all(&target, Some("qwen3.8-27b"), &loaded("gemma4-31b", false)),
            Some(NOT_LOADED)
        );
        assert_eq!(
            left_out_of_check_all(&target, Some("qwen3.8-27b"), &loaded("qwen3.8-27b", true)),
            Some(IN_USE)
        );
        assert_eq!(
            left_out_of_check_all(&target, Some("qwen3.8-27b"), &loaded("qwen3.8-27b", false)),
            None
        );
        // A retired name runs the model it maps to.
        assert_eq!(
            left_out_of_check_all(&target, Some("gemma4"), &loaded("qwen3.8-27b", false)),
            None
        );
        // Nothing else is left out: Ollama reports no request in flight.
        for other in [
            CheckTarget::chat("ollama", None),
            CheckTarget::chat("openai", None),
            CheckTarget::speech("base.en"),
        ] {
            assert_eq!(
                left_out_of_check_all(&other, Some("m"), &LocalLoad::default()),
                None
            );
        }
    }

    #[tokio::test]
    async fn a_rows_check_waits_behind_the_lease() {
        let busy = Arc::new(AtomicBool::new(true));
        let notes = Arc::new(Mutex::new(Vec::<Option<&'static str>>::new()));
        let sink: ProgressSink = {
            let notes = notes.clone();
            Arc::new(move |progress| {
                if let Progress::Waiting(note) = progress {
                    notes.lock().unwrap().push(note);
                }
            })
        };
        let cancel = CancellationToken::new();
        let waiting = {
            let busy = busy.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                let probe = || {
                    let busy = busy.clone();
                    async move { busy.load(Ordering::SeqCst) }
                };
                wait_for_lease(probe, &sink, &cancel).await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(notes.lock().unwrap().clone(), [Some(WAITING_FOR_CHAT)]);
        assert!(
            !waiting.is_finished(),
            "it waits while the chat holds the server"
        );
        busy.store(false, Ordering::SeqCst);
        assert!(waiting.await.unwrap(), "it goes on once the lease is free");
        assert_eq!(
            notes.lock().unwrap().clone(),
            [Some(WAITING_FOR_CHAT), None]
        );

        // Stopped while waiting.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let probe = || async { true };
        assert!(!wait_for_lease(probe, &quiet(), &cancel).await);
    }

    /// A checker that records how many targets run at once and, when `gate` is
    /// set, holds every check until it is opened or stopped.
    struct Counting {
        now: AtomicUsize,
        most: AtomicUsize,
        calls: AtomicUsize,
        gate: Option<Arc<Notify>>,
        hold: Duration,
    }

    impl Counting {
        fn new(gate: Option<Arc<Notify>>, hold: Duration) -> Arc<Self> {
            Arc::new(Self {
                now: AtomicUsize::new(0),
                most: AtomicUsize::new(0),
                calls: AtomicUsize::new(0),
                gate,
                hold,
            })
        }
    }

    #[async_trait]
    impl Checker for Counting {
        async fn check(
            &self,
            target: &CheckTarget,
            cancel: CancellationToken,
            progress: ProgressSink,
        ) -> ModelCheck {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            let started_at = Utc::now();
            let mut run = Runner::new(&["Reply"], "Fake", Place::Chat, cancel, progress);
            let gate = self.gate.clone();
            let hold = self.hold;
            run.step("Reply", Duration::from_secs(30), async move {
                match gate {
                    Some(gate) => gate.notified().await,
                    None => tokio::time::sleep(hold).await,
                }
                pass("It answered.", ())
            })
            .await;
            self.now.fetch_sub(1, Ordering::SeqCst);
            run.finish(target.clone(), None, started_at)
        }

        async fn reads(&self) -> Reads {
            Arc::new(|_: &CheckTarget, _: &str| false)
        }
    }

    async fn settle(jobs: &CheckJobs, id: &str) -> CheckJobView {
        tokio::time::timeout(Duration::from_secs(10), jobs.wait(id))
            .await
            .expect("the job ends")
            .expect("the job is kept")
    }

    #[tokio::test]
    async fn at_most_four_targets_run_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let checker = Counting::new(None, Duration::from_millis(60));
        let jobs = CheckJobs::new(checker.clone(), Store::at(dir.path()));
        let targets: Vec<CheckTarget> = (0..10)
            .map(|i| CheckTarget::chat(&format!("provider_{i}"), None))
            .collect();
        let id = jobs.start(targets, None);
        let view = settle(&jobs, &id).await;
        assert!(view.done);
        assert_eq!(checker.calls.load(Ordering::SeqCst), 10);
        let most = checker.most.load(Ordering::SeqCst);
        assert!(most <= MAX_RUNNING_TARGETS, "{most} ran at once");
        assert!(most >= 2, "targets did run side by side ({most})");
        // Every result was kept, one file each.
        let store = Store::at(dir.path());
        for target in view.targets {
            assert_eq!(target.phase, TargetPhase::Done);
            assert!(store.read(&target.target.id()).is_some());
        }
    }

    #[tokio::test]
    async fn a_second_request_joins_the_running_job() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Arc::new(Notify::new());
        let checker = Counting::new(Some(gate.clone()), Duration::ZERO);
        let jobs = CheckJobs::new(checker.clone(), Store::at(dir.path()));
        let target = CheckTarget::chat("openai", None);
        let first = jobs.start(vec![target.clone()], None);
        let second = jobs.start(vec![target.clone()], None);
        assert_ne!(first, second);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(jobs.checking(&target.id()));
        gate.notify_waiters();
        let a = settle(&jobs, &first).await;
        let b = settle(&jobs, &second).await;
        assert_eq!(checker.calls.load(Ordering::SeqCst), 1, "checked once");
        assert_eq!(a.targets[0].result, b.targets[0].result);
        assert_eq!(
            a.targets[0].result.as_ref().map(|r| r.outcome),
            Some(Outcome::Passed)
        );
        assert!(!jobs.checking(&target.id()));
    }

    #[tokio::test]
    async fn one_caller_stopping_leaves_the_other_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Arc::new(Notify::new());
        let checker = Counting::new(Some(gate.clone()), Duration::ZERO);
        let jobs = CheckJobs::new(checker.clone(), Store::at(dir.path()));
        let target = CheckTarget::chat("anthropic", None);
        let first = jobs.start(vec![target.clone()], None);
        let second = jobs.start(vec![target.clone()], None);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let stopped = jobs.cancel(&first).expect("kept");
        assert!(stopped.done && stopped.stopped);
        assert_eq!(stopped.targets[0].phase, TargetPhase::Stopped);
        assert!(jobs.checking(&target.id()), "the other caller still waits");

        gate.notify_waiters();
        let other = settle(&jobs, &second).await;
        assert_eq!(other.targets[0].phase, TargetPhase::Done);
        assert_eq!(
            other.targets[0].result.as_ref().map(|r| r.outcome),
            Some(Outcome::Passed)
        );

        // When the last caller stops, the target is cancelled and nothing is kept.
        let lone = CheckTarget::chat("google", None);
        let only = jobs.start(vec![lone.clone()], None);
        tokio::time::sleep(Duration::from_millis(50)).await;
        jobs.cancel(&only);
        tokio::time::timeout(Duration::from_secs(5), async {
            while jobs.checking(&lone.id()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the target was cancelled");
        assert!(Store::at(dir.path()).read(&lone.id()).is_none());
    }

    #[test]
    fn a_coding_agent_signed_out_reads_signed_out() {
        let mut check = ModelCheck::passed_for_tests(CheckTarget::chat("codex", None), Utc::now());
        check.outcome = Outcome::Failed;
        let mut step =
            StepResult::new("Signed in", Outcome::Failed, "Installed but signed out.", 1);
        step.class = Some("auth".into());
        check.steps = vec![step];
        assert_eq!(
            super::super::status::state_for(true, false, Some(&check)),
            super::super::status::RowState::SignedOut
        );
    }

    /// Recorded 2026-12-06 from `claude -p` on an account at its weekly limit.
    const CLAUDE_WEEKLY_LIMIT: &str =
        "You've hit your weekly limit, resets Dec 10 at 8am (America/Los_Angeles)";
    /// Recorded the same day from `codex exec`, as the receipt quotes it.
    const CODEX_USAGE_LIMIT: &str =
        "You've hit your usage limit ... try again at Dec 9th, 2026 11:26 PM";
    /// The same Codex limit with the sentence in the middle that the receipt
    /// elides: links and an upgrade offer, none of which may be repeated.
    const CODEX_USAGE_LIMIT_WHOLE: &str = "You've hit your usage limit. Upgrade to Pro \
         (https://chatgpt.com/explore/pro), visit https://chatgpt.com/codex/settings/usage to \
         purchase more credits or try again at Dec 9th, 2026 11:26 PM.";

    fn failed(error: ProviderError, display: &str) -> Fail {
        match provider_failure::<()>(&error, display, Place::Chat) {
            Err(fail) => fail,
            Ok(_) => panic!("a provider error is a failed step"),
        }
    }

    #[test]
    fn a_usage_limit_names_the_limit_and_when_it_resets() {
        assert_eq!(
            UsageLimit::read(CLAUDE_WEEKLY_LIMIT),
            Some(UsageLimit {
                limit: "weekly limit",
                resets: Some("resets Dec 10 at 8am (America/Los_Angeles)".into()),
            })
        );
        for text in [CODEX_USAGE_LIMIT, CODEX_USAGE_LIMIT_WHOLE] {
            assert_eq!(
                UsageLimit::read(text),
                Some(UsageLimit {
                    limit: "usage limit",
                    resets: Some("resets at Dec 9th, 2026 11:26 PM".into()),
                }),
                "{text}"
            );
        }

        let claude = failed(
            ProviderError::RequestFailed(CLAUDE_WEEKLY_LIMIT.into()),
            "Claude Code",
        );
        assert_eq!(claude.sentence, "The account hit its weekly limit.");
        assert_eq!(claude.class, Some(ProviderErrorKind::RateLimit));
        assert_eq!(
            claude.fix.as_deref(),
            Some(
                "Claude Code's weekly limit resets Dec 10 at 8am (America/Los_Angeles). Check \
                 again then."
            )
        );

        let codex = failed(
            ProviderError::ExecutionError(CODEX_USAGE_LIMIT_WHOLE.into()),
            "Codex",
        );
        assert_eq!(codex.sentence, "The account hit its usage limit.");
        assert_eq!(
            codex.fix.as_deref(),
            Some("Codex's usage limit resets at Dec 9th, 2026 11:26 PM. Check again then.")
        );
        assert!(
            !codex.fix.unwrap().contains("http"),
            "nothing but the time is kept from the vendor's text"
        );
    }

    #[test]
    fn a_usage_limit_with_no_time_still_names_the_limit() {
        let limit = UsageLimit::read("Claude AI usage limit reached|1787288400").unwrap();
        assert_eq!(limit.limit, "usage limit");
        assert_eq!(limit.resets, None);
        assert_eq!(
            limit.fix("Claude Code"),
            "Claude Code's usage limit is reached. Check again once it resets."
        );

        // A "time" that does not read as one is left out rather than repeated.
        let odd = UsageLimit::read(
            "You've hit your weekly limit, resets sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        )
        .unwrap();
        assert_eq!(odd.limit, "weekly limit");
        assert_eq!(odd.resets, None);
    }

    #[test]
    fn other_errors_are_not_usage_limits() {
        for text in [
            "Rate limit exceeded",
            "HTTP 429 Too Many Requests",
            "The request exceeds the context limit of the model",
            "Your credit balance is too low",
            "the Codex turn failed",
            "the usage limit for this chat is set in Settings",
        ] {
            assert_eq!(UsageLimit::read(text), None, "{text}");
        }
        // And they keep their own class and sentence.
        let quota = failed(
            ProviderError::RequestFailed("Your credit balance is too low".into()),
            "Anthropic",
        );
        assert_eq!(quota.class, Some(ProviderErrorKind::Quota));
        assert_eq!(quota.sentence, class_sentence(ProviderErrorKind::Quota));
    }
}
