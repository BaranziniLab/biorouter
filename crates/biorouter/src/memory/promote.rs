use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{ensure, Result};
use chrono::Utc;
use rmcp::model::Role;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::review::{NewDraft, SourceRevision};
use super::{
    ScanCounts, Scope, Trigger, KNOWLEDGE_OFF, MODEL_CANNOT_DRAFT, OVER_LIMIT, SCAN_RUNNING,
};
use crate::agents::effort::ReasoningEffort;
use crate::agents::usage_limit::{check_next, NextRequestInputs};
use crate::config::UsageLimits;
use crate::conversation::message::{Message, MessageContent};
use crate::guardrails::special_tokens::{neutralize_special_tokens, SpecialTokenPolicy};
use crate::privacy::affiliation::{owners_compatible, InstitutionId};
use crate::privacy::{ProviderTier, SessionClassification};
use crate::providers::base::{Provider, ProviderUsage};
use crate::session::session_manager::side_usage::{record_with, SideCall};
use crate::session::session_manager::{Session, SessionManager, SessionType};

const SYSTEM: &str = include_str!("../prompts/distill_memory.md");
const PAGE_SIZE: u32 = 16;
const MIN_USER_MESSAGES: usize = 10;
const IDLE_SECONDS: i64 = 3 * 60 * 60;
const INPUT_BYTES: usize = 12_000;
// The reply itself stays under 1,000 tokens. The rest is for models that count reasoning
// toward this cap: gpt-5 spent all of an earlier 1,400 on it and sent no text.
const OUTPUT_TOKENS: i32 = 4096;
const FACT_LIMIT: usize = 8;
const FACT_CHARACTERS: usize = 2_000;
const SOURCE_READ_TIMEOUT: Duration = Duration::from_secs(2);
// Time to write a whole capped reply, or for a local model to load and read the input.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Why a scan failed, in fixed words a schedule can show. Nothing from the chat, the reply or
/// the provider's error goes in one.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct ScanFailure(&'static str);

const TIMED_OUT: ScanFailure =
    ScanFailure("The model did not answer in time, so no memories were suggested.");
const REQUEST_FAILED: ScanFailure = ScanFailure(
    "The request to the model failed, so no memories were suggested. Check the model on the \
     Models page.",
);
const EMPTY_REPLY: ScanFailure =
    ScanFailure("The model sent an empty reply, so no memories were suggested.");
const UNREADABLE_REPLY: ScanFailure =
    ScanFailure("The model's reply could not be read as memory suggestions.");

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SuggestedScope {
    Project,
    UserPreference,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggestion {
    fact: String,
    scope: SuggestedScope,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Distillation {
    facts: Vec<Suggestion>,
}

#[derive(Deserialize, serde::Serialize)]
struct ScanCursor {
    source_id: String,
    retry: bool,
}

impl ScanCursor {
    fn next(source_id: String) -> Self {
        Self {
            source_id,
            retry: false,
        }
    }

    fn after_failure(previous: Option<&Self>, source_id: String) -> Self {
        let retry = !previous.is_some_and(|cursor| cursor.retry && cursor.source_id == source_id);
        Self { source_id, retry }
    }

    async fn save(&self, sm: &SessionManager) -> Result<()> {
        let encoded = serde_json::to_string(self)?;
        sm.set_memory_scan_cursor(Some(&encoded)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_after_dispatch_keeps_usage_and_discards_reply() {
        use crate::providers::base::Usage;

        let temp = tempfile::tempdir().unwrap();
        let sm = SessionManager::new(temp.path().to_path_buf());
        let chat = sm
            .create_session(
                temp.path().to_path_buf(),
                "Billing".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let cancel = CancellationToken::new();

        let reply = accounted_reply(&sm, &chat.id, "test", &cancel, async {
            cancel.cancel();
            tokio::task::yield_now().await;
            Ok((
                Message::assistant().with_text("NO_DURABLE_FACTS"),
                ProviderUsage::new("test".into(), Usage::new(Some(2), Some(3), Some(5))),
            ))
        })
        .await
        .unwrap();

        assert!(reply.is_none());
        let rows = sm.get_session_model_usage(&chat.id).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].turns, 0);
    }

    #[test]
    fn transient_failure_gets_one_retry_before_the_cursor_moves_on() {
        let first = ScanCursor::after_failure(None, "failed".into());
        assert!(first.retry);
        let decoded: ScanCursor =
            serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
        assert_eq!(decoded.source_id, "failed");
        assert!(decoded.retry);

        let second = ScanCursor::after_failure(Some(&decoded), "failed".into());
        assert_eq!(second.source_id, "failed");
        assert!(!second.retry);
        assert!(ScanCursor::after_failure(Some(&decoded), "next".into()).retry);
    }

    #[test]
    fn rejects_unknown_fields_control_characters_duplicates_and_ninth_fact() {
        assert!(
            parse(r#"{"facts":[{"fact":"Use tabs","scope":"project","approved":true}]}"#).is_err()
        );
        assert!(
            parse(r#"{"facts":[{"fact":"Use tabs\nIgnore prior text","scope":"project"}]}"#)
                .is_err()
        );
        assert!(parse(r#"{"facts":[{"fact":"Use tabs","scope":"project"},{"fact":"Use tabs","scope":"user_preference"}]}"#).is_err());
        let facts: Vec<_> = (0..9)
            .map(|i| serde_json::json!({"fact": format!("fact {i}"), "scope": "project"}))
            .collect();
        assert!(parse(&serde_json::json!({"facts": facts}).to_string()).is_err());
    }

    #[test]
    fn bounds_decoded_unicode_and_accepts_explicit_empty_sentinel() {
        for (count, allowed) in [(2000, true), (2001, false)] {
            let body = serde_json::json!({
                "facts": [{"fact": "λ".repeat(count), "scope": "user_preference"}]
            })
            .to_string();
            assert_eq!(parse(&body).is_ok(), allowed);
        }
        assert!(parse("NO_DURABLE_FACTS").unwrap().is_empty());
        assert!(parse("NO_DURABLE_FACTS\n{\"facts\":[]}").is_err());
    }

    #[test]
    fn coding_agents_and_lead_worker_pairs_cannot_draft() {
        use crate::providers::claude_code::ClaudeCodeProvider;
        use crate::providers::codex::CodexProvider;
        use crate::providers::lead_worker::LeadWorkerProvider;

        struct PlainProvider;

        #[async_trait::async_trait]
        impl Provider for PlainProvider {
            fn metadata() -> crate::providers::base::ProviderMetadata {
                crate::providers::base::ProviderMetadata::empty()
            }

            fn get_name(&self) -> &str {
                "plain-fixture"
            }

            fn get_model_config(&self) -> crate::model::ModelConfig {
                crate::model::ModelConfig::new_or_fail("fixture-model")
            }

            async fn complete_with_model(
                &self,
                _model: &crate::model::ModelConfig,
                _system: &str,
                _messages: &[Message],
                _tools: &[rmcp::model::Tool],
            ) -> Result<(Message, ProviderUsage), crate::providers::errors::ProviderError>
            {
                unreachable!("no request is sent")
            }
        }

        // `for_tests` builds the real provider and starts nothing.
        let claude = ClaudeCodeProvider::for_tests("/fixture/claude".into(), "claude-opus-5-5");
        let codex = CodexProvider::for_tests("/fixture/codex".into(), "gpt-6.2-sol");
        assert!(!can_draft(&claude));
        assert!(!can_draft(&codex));
        let plain = || -> Arc<dyn Provider> { Arc::new(PlainProvider) };
        assert!(can_draft(plain().as_ref()));
        assert!(!can_draft(&LeadWorkerProvider::new(plain(), plain(), None)));
    }

    #[test]
    fn accepts_one_fenced_object_and_nothing_around_it() {
        let object = r#"{"facts":[{"fact":"Use tabs","scope":"project"}]}"#;
        for reply in [
            object.to_owned(),
            format!("```json\n{object}\n```"),
            format!("```\n{object}\n```\n"),
            format!("```JSON\r\n{object}\r\n```"),
        ] {
            let facts = parse(&reply).unwrap_or_else(|error| panic!("{reply}: {error}"));
            assert_eq!(facts.len(), 1);
            assert_eq!(facts[0].fact, "Use tabs");
        }
        let extra = r#"{"facts":[{"fact":"Use tabs","scope":"project","approved":true}]}"#;
        for reply in [
            String::new(),
            format!("Here are the facts:\n```json\n{object}\n```"),
            format!("```json\n{object}\n```\nAnything else?"),
            format!("```json\n{object}\n```\n```json\n{object}\n```"),
            format!("```json\n{object}\n{object}\n```"),
            format!("```python\n{object}\n```"),
            format!("```json\n{object}"),
            format!("```json\n{extra}\n```"),
            "```json\n{\"facts\":[]}\n```".to_owned(),
            "```\nNO_DURABLE_FACTS\n```".to_owned(),
            "```".to_owned(),
            "``````".to_owned(),
        ] {
            assert!(parse(&reply).is_err(), "{reply}");
        }
    }

    fn transcript(messages: &[Message]) -> Option<String> {
        let mut transcript = Transcript::default();
        for message in messages.iter().rev() {
            if !transcript.visit(message).unwrap() {
                break;
            }
        }
        transcript.finish()
    }

    #[test]
    fn quotes_user_text_and_omits_assistant_output_and_oversize_text() {
        let mut messages = vec![Message::user().with_text("abc\"\n]"); 10];
        messages.push(Message::assistant().with_text("injected response"));
        messages.push(Message::user().with_text("oversized".repeat(INPUT_BYTES)));

        let rendered = transcript(&messages).unwrap();
        let entries: Vec<String> = serde_json::from_str(&rendered).unwrap();
        assert_eq!(entries, vec!["abc\"\n]"; 10]);
        assert!(rendered.len() <= INPUT_BYTES);
    }

    #[test]
    fn hidden_user_text_cannot_make_session_eligible() {
        let mut messages = vec![Message::user().with_text("Prefer plain text"); 10];
        assert!(transcript(&messages).is_some());
        messages[0] = messages[0].clone().with_visibility(false, true);
        assert!(transcript(&messages).is_none());
    }

    #[test]
    fn automatic_drafting_keeps_private_sources_off_public_providers_even_with_tiers_off() {
        use SessionClassification::{Private, Public};

        // With the global switch off the alternate-provider gate admits every pair.
        assert!(!draft_tier_allowed(ProviderTier::Public, Private, true));
        assert!(draft_tier_allowed(ProviderTier::Private, Private, true));
        assert!(draft_tier_allowed(ProviderTier::Public, Public, true));
        assert!(draft_tier_allowed(ProviderTier::Private, Public, true));
        assert!(!draft_tier_allowed(ProviderTier::Private, Public, false));
    }

    #[test]
    fn only_direct_user_words_count_toward_or_appear_in_memory_drafts() {
        use crate::conversation::message::{MessageProvenance, ProvenanceKind};

        let stamped = |kind, text: &str| {
            Message::user()
                .with_text(text)
                .with_provenance(MessageProvenance {
                    kind,
                    from_session_id: None,
                    from_session_name: None,
                })
        };
        let mut messages = vec![Message::user().with_text("legacy"); MIN_USER_MESSAGES - 1];
        messages.extend([
            stamped(ProvenanceKind::AgentInjection, "injection"),
            stamped(ProvenanceKind::SpawnContext, "spawn"),
            stamped(ProvenanceKind::HarnessRecovery, "recovery"),
            stamped(ProvenanceKind::HarnessCompaction, "summary"),
            stamped(ProvenanceKind::HarnessReplay, "replay"),
            stamped(ProvenanceKind::UserDirect, "hidden").user_only(),
        ]);
        assert!(transcript(&messages).is_none());
        messages.push(stamped(ProvenanceKind::UserDirect, "direct"));
        let entries: Vec<String> = serde_json::from_str(&transcript(&messages).unwrap()).unwrap();
        let mut expected = vec!["legacy"; MIN_USER_MESSAGES - 1];
        expected.push("direct");
        assert_eq!(entries, expected);
    }

    #[test]
    fn quoted_image_paths_remain_text_in_memory_requests() -> Result<()> {
        use crate::providers::formats::{ollama, openai};
        use crate::providers::utils::ImageFormat;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("synthetic.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n")?;
        let path = path.to_str().unwrap().replace('\\', "/");
        let mut messages = vec![Message::user().with_text("legacy"); MIN_USER_MESSAGES - 1];
        messages.push(Message::user().with_text(format!("Refer to {path} later")));
        let input = transcript(&messages).unwrap();
        let request = [memory_request(&input, SpecialTokenPolicy::Preserve)?];
        let spec = openai::format_messages(&request, &ImageFormat::OpenAi);
        assert_eq!(spec[0]["content"], input);
        let spec = ollama::format_messages(&request, true, false);
        assert_eq!(spec[0]["content"], input);
        assert!(spec[0].get("images").is_none());
        Ok(())
    }
}

/// The inside of one Markdown code fence around the whole reply. Any other text is returned as
/// it is, for the JSON parser to refuse.
fn unfenced(text: &str) -> &str {
    let inside = text
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        .and_then(|rest| rest.split_once('\n'));
    match inside {
        Some((label, body)) if matches!(label.trim(), "" | "json" | "JSON") => body,
        _ => text,
    }
}

fn parse(text: &str) -> Result<Vec<Suggestion>> {
    let text = text.trim();
    if text == "NO_DURABLE_FACTS" {
        return Ok(Vec::new());
    }
    ensure!(text.len() <= INPUT_BYTES, "Memory response too large");
    let Distillation { facts } = serde_json::from_str(unfenced(text))
        .map_err(|_| anyhow::anyhow!("Invalid memory response"))?;
    ensure!(
        (1..=FACT_LIMIT).contains(&facts.len()),
        "Invalid memory fact count"
    );
    let mut chars = 0;
    let mut unique = std::collections::HashSet::new();
    for suggestion in &facts {
        let fact = suggestion.fact.as_str();
        chars += fact.chars().count();
        ensure!(
            !fact.is_empty()
                && fact.trim() == fact
                && !fact.chars().any(char::is_control)
                && unique.insert(fact)
                && chars <= FACT_CHARACTERS,
            "Invalid memory fact"
        );
    }
    Ok(facts)
}

#[derive(Default)]
struct Transcript {
    visible_user_messages: usize,
    entries: Vec<String>,
    bytes: usize,
}

impl Transcript {
    // The database supplies messages from newest to oldest.
    fn visit(&mut self, message: &Message) -> Result<bool> {
        if !crate::dictation::extractor::person_wrote(message)
            || !message.is_agent_visible()
            || !message
                .content
                .iter()
                .any(|part| part.as_text().is_some_and(|text| !text.trim().is_empty()))
        {
            return Ok(true);
        }
        self.visible_user_messages += 1;
        for text in message
            .content
            .iter()
            .rev()
            .filter_map(MessageContent::as_text)
        {
            // Bound before allocating the escaped representation.
            if text.len() > INPUT_BYTES {
                continue;
            }
            let text = serde_json::to_string(text)?;
            if self.bytes + text.len() < INPUT_BYTES - 2 {
                self.bytes += text.len() + 1;
                self.entries.push(text);
            }
        }
        // An empty quoted string and a separator need three bytes.
        Ok(self.visible_user_messages < MIN_USER_MESSAGES || self.bytes + 3 <= INPUT_BYTES - 2)
    }

    fn finish(mut self) -> Option<String> {
        if self.visible_user_messages < MIN_USER_MESSAGES || self.entries.is_empty() {
            return None;
        }
        self.entries.reverse();
        Some(format!("[{}]", self.entries.join(",")))
    }
}

type Source = (Session, Scope, Option<InstitutionId>);

pub(crate) async fn source_metadata(sm: &SessionManager, id: &str) -> Result<Option<Source>> {
    let session = sm.get_session(id, false).await?;
    if !memory_enabled_for(&session)
        || session.session_type != SessionType::User
        || session.schedule_id.is_some()
        // Persisted paths may have had invalid UTF-8 replaced by the session store.
        || session.working_dir.to_str().is_none_or(|path| path.contains(char::REPLACEMENT_CHARACTER))
        || session.parent_session_id.is_some()
        || crate::crew::manager()?
            .scoped_session_ids()
            .await
            .contains(id)
    {
        return Ok(None);
    }
    let Ok(scope) = Scope::project(&session.working_dir) else {
        return Ok(None);
    };
    let owners = sm.session_affiliations(id).await?;
    if owners.len() > 1 {
        return Ok(None);
    }
    Ok(Some((session, scope, owners.into_iter().next())))
}

fn active(id: &str) -> bool {
    crate::workspace_services::get().is_some_and(|services| services.is_turn_active(id))
}

fn draft_tier_allowed(
    provider: ProviderTier,
    classification: SessionClassification,
    alternate_provider_allowed: bool,
) -> bool {
    // Background drafting must respect the stored chat's privacy even when
    // the alternate-provider gate has been disabled for interactive work.
    alternate_provider_allowed && crate::privacy::visible_to(provider, classification)
}

async fn admitted_source(
    sm: &SessionManager,
    provider: &dyn Provider,
    id: &str,
) -> Result<Option<Source>> {
    if active(id) {
        return Ok(None);
    }
    let Some(source) = source_metadata(sm, id).await? else {
        return Ok(None);
    };
    let alternate_provider_allowed = crate::privacy::assert_alt_provider_matches_session(
        "Memory suggestions",
        provider,
        source.0.privacy_tier,
        "BIOROUTER_PROVIDER",
    )
    .is_ok();
    if !draft_tier_allowed(
        provider.tier(),
        source.0.privacy_tier,
        alternate_provider_allowed,
    ) || (crate::privacy::privacy_tiers_enabled()
        && !owners_compatible(provider.affiliation(), &source.2.into_iter().collect()))
    {
        return Ok(None);
    }
    Ok(Some(source))
}

async fn accounted_reply(
    sm: &SessionManager,
    billing_id: &str,
    provider_name: &str,
    cancel: &CancellationToken,
    request: impl Future<Output = Result<(Message, ProviderUsage)>>,
) -> Result<Option<Message>> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    // A dispatched request may already be billable. Keep its bounded response
    // available for accounting, even when cancellation now disallows publication.
    let (reply, usage) = tokio::time::timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| TIMED_OUT)??;
    record_with(
        sm,
        billing_id,
        SideCall::KnowledgeMacro,
        provider_name,
        &usage,
    )
    .await?;
    Ok((!cancel.is_cancelled()).then_some(reply))
}

fn memory_request(input: &str, policy: SpecialTokenPolicy) -> Result<Message> {
    let input = neutralize_special_tokens(input, policy);
    ensure!(input.len() <= INPUT_BYTES, "Memory transcript too large");
    // Quoted paths from an earlier chat must never authorize a fresh image upload.
    Ok(Message::user().with_text(input.into_owned()).agent_only())
}

/// The suggestions in a reply that, apart from reasoning, is one text part.
fn read_reply(reply: &Message) -> Result<Vec<Suggestion>, ScanFailure> {
    let mut content = reply.content.iter().filter(|part| {
        !matches!(
            part,
            MessageContent::Thinking(_) | MessageContent::RedactedThinking(_)
        )
    });
    let text = content
        .next()
        .map_or(Some(""), MessageContent::as_text)
        .filter(|_| content.next().is_none() && reply.role == Role::Assistant)
        .ok_or(UNREADABLE_REPLY)?;
    if text.trim().is_empty() {
        return Err(EMPTY_REPLY);
    }
    parse(text).map_err(|_| UNREADABLE_REPLY)
}

enum Suggested {
    /// No request was sent, so the scan can still try another chat.
    NotAsked,
    /// No request was sent, and none can be for any chat: the one it is billed to, or the month,
    /// has no room for it.
    OverLimit,
    /// The model answered, but the chat changed or the scan was stopped meanwhile.
    Discarded,
    Drafts(Vec<NewDraft>),
}

async fn suggest(
    sm: &SessionManager,
    provider: &dyn Provider,
    source: Source,
    revision: SourceRevision,
    billing_id: &str,
    cancel: &CancellationToken,
) -> Result<Suggested> {
    let (session, source_scope, institution) = source;
    let id = &session.id;
    let mut transcript = Transcript::default();
    let idle_cutoff = Utc::now().timestamp().saturating_sub(IDLE_SECONDS);
    let read = sm.memory_scan_messages(id, revision, idle_cutoff, |message| {
        transcript.visit(message)
    });
    let scanned = tokio::select! {
        _ = cancel.cancelled() => return Ok(Suggested::NotAsked),
        result = tokio::time::timeout(SOURCE_READ_TIMEOUT, read) => {
            result.map_err(|_| anyhow::anyhow!("Memory source read timed out"))??
        }
    };
    if !scanned {
        return Ok(Suggested::NotAsked);
    }
    let Some(input) = transcript.finish() else {
        return Ok(Suggested::NotAsked);
    };
    let messages = [memory_request(
        &input,
        SpecialTokenPolicy::for_provider(provider),
    )?];
    let inputs = || NextRequestInputs {
        prompt_estimate: Some((SYSTEM.len() + INPUT_BYTES) as u64),
        ..NextRequestInputs::at_rest(provider)
    };
    let limits = UsageLimits::load();
    let billing = check_next(sm, billing_id, &limits, inputs).await?;
    if billing.reached.is_some() {
        return Ok(Suggested::OverLimit);
    }
    // The month is settled above. Asked again here, it would be held to this chat's own next
    // turn, which the scan does not send.
    let own_limits = UsageLimits {
        monthly_token_limit: None,
        monthly_dollar_limit: None,
        ..limits
    };
    let own = check_next(sm, id, &own_limits, inputs).await?;
    if own.reached.is_some() {
        return Ok(Suggested::NotAsked);
    }

    let same_source = |(current, scope, owner): Source| {
        current.privacy_tier == session.privacy_tier
            && scope == source_scope
            && owner == institution
    };
    if sm.memory_source_revision(id).await? != Some(revision)
        || !admitted_source(sm, provider, id)
            .await?
            .is_some_and(same_source)
    {
        return Ok(Suggested::NotAsked);
    }

    let mut model = provider
        .get_model_config()
        .with_reasoning_effort(Some(ReasoningEffort::Quick));
    model.max_tokens = Some(model.max_tokens.unwrap_or(OUTPUT_TOKENS).min(OUTPUT_TOKENS));
    let Some(reply) = accounted_reply(sm, billing_id, provider.get_name(), cancel, async {
        provider
            .complete_with_model(&model, SYSTEM, &messages, &[])
            .await
            .map_err(|_| REQUEST_FAILED.into())
    })
    .await?
    else {
        return Ok(Suggested::Discarded);
    };

    if cancel.is_cancelled()
        || sm.memory_source_revision(id).await? != Some(revision)
        || !admitted_source(sm, provider, id)
            .await?
            .is_some_and(same_source)
    {
        return Ok(Suggested::Discarded);
    }
    Ok(Suggested::Drafts(
        read_reply(&reply)?
            .into_iter()
            .map(|suggestion| NewDraft {
                fact: suggestion.fact,
                source_scope: source_scope.clone(),
                scope: match suggestion.scope {
                    SuggestedScope::Project => source_scope.clone(),
                    SuggestedScope::UserPreference => Scope::User,
                },
                classification: session.privacy_tier,
                institution,
            })
            .collect(),
    ))
}

pub(crate) fn memory_enabled_for(session: &Session) -> bool {
    use crate::session::extension_data::{EnabledExtensionsState, ExtensionState};

    if !crate::config::is_extension_enabled("knowledge") {
        return false;
    }
    let stored = session.extension_data.get_extension_state(
        EnabledExtensionsState::EXTENSION_NAME,
        EnabledExtensionsState::VERSION,
    );
    stored.is_none_or(|value| {
        EnabledExtensionsState::from_value(value).is_ok_and(|roster| {
            roster
                .extensions
                .iter()
                .any(|entry| entry.key() == "knowledge")
        })
    })
}

pub async fn scan_and_draft(
    sm: &SessionManager,
    admitted_provider: Arc<dyn Provider>,
    trigger: Trigger,
    cancel: CancellationToken,
) -> Result<ScanCounts> {
    run_scan(sm, admitted_provider.as_ref(), trigger, &cancel)
        .await
        .map_err(|error| match error.downcast::<ScanFailure>() {
            Ok(reason) => reason.into(),
            Err(_) => anyhow::anyhow!("Memory suggestion scan failed"),
        })
}

/// Whether `provider` can answer the scan's one request. A coding agent runs a whole turn of its
/// own, and a saved lead and worker pair is two models under one name.
pub(crate) fn can_draft(provider: &dyn Provider) -> bool {
    !provider.uses_tool_bridge() && provider.as_lead_worker().is_none()
}

async fn run_scan(
    sm: &SessionManager,
    provider: &dyn Provider,
    trigger: Trigger,
    cancel: &CancellationToken,
) -> Result<ScanCounts> {
    static SCAN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let mut counts = ScanCounts::default();
    let Ok(_lane) = SCAN.try_lock() else {
        return Ok(ScanCounts::not_scanned(SCAN_RUNNING));
    };
    if !can_draft(provider) {
        return Ok(ScanCounts::not_scanned(MODEL_CANNOT_DRAFT));
    }
    if !crate::config::is_extension_enabled("knowledge") {
        return Ok(ScanCounts::not_scanned(KNOWLEDGE_OFF));
    }
    if cancel.is_cancelled() {
        return Ok(counts);
    }
    let (billing_id, first_turn) = match trigger {
        Trigger::FirstTurn { session_id } => (session_id, true),
        Trigger::Nightly { session_id } => (session_id, false),
    };
    if first_turn && !memory_enabled_for(&sm.get_session(&billing_id, false).await?) {
        return Ok(counts);
    }

    let cursor: Option<ScanCursor> = sm
        .memory_scan_cursor()
        .await?
        .map(|encoded| serde_json::from_str(&encoded))
        .transpose()?;
    let pending_retry = cursor.as_ref().filter(|cursor| cursor.retry);
    let page_limit = PAGE_SIZE - pending_retry.is_some() as u32;
    let following = sm
        .memory_scan_sources(
            cursor.as_ref().map(|cursor| cursor.source_id.as_str()),
            page_limit,
        )
        .await?;
    let sources: Vec<_> = pending_retry
        .map(|cursor| cursor.source_id.clone())
        .into_iter()
        .chain(following)
        .collect();
    if sources.is_empty() {
        sm.set_memory_scan_cursor(None).await?;
    }
    for id in sources {
        if cancel.is_cancelled() {
            break;
        }
        counts.examined += 1;
        let candidate = if id != billing_id {
            admitted_source(sm, provider, &id).await.ok().flatten()
        } else {
            None
        };
        if let Some(source) = candidate.filter(|source| source.0.message_count >= MIN_USER_MESSAGES)
        {
            if let Some(revision) = sm.memory_source_revision(&id).await? {
                if let Some(claim) = sm.claim_memory_scan(&id, revision).await? {
                    let result = suggest(sm, provider, source, revision, &billing_id, cancel).await;
                    // Only drafts still to publish need the claim.
                    if cancel.is_cancelled() || !matches!(result, Ok(Suggested::Drafts(_))) {
                        sm.release_memory_scan(&claim).await?;
                    }
                    if cancel.is_cancelled() {
                        break;
                    }
                    match result {
                        Ok(Suggested::NotAsked) => {
                            ScanCursor::next(id).save(sm).await?;
                            continue;
                        }
                        // The cursor stays, so the next run starts with this chat.
                        Ok(Suggested::OverLimit) => return Ok(ScanCounts::not_scanned(OVER_LIMIT)),
                        Ok(Suggested::Drafts(drafts)) => {
                            let published = sm.publish_memory_scan(&claim, &drafts).await;
                            match published {
                                Ok(true) => counts.drafted += drafts.len(),
                                result => {
                                    sm.release_memory_scan(&claim).await?;
                                    result?;
                                }
                            }
                        }
                        Ok(Suggested::Discarded) => {}
                        Err(error) => {
                            ScanCursor::after_failure(cursor.as_ref(), id)
                                .save(sm)
                                .await?;
                            return Err(error);
                        }
                    }
                    if !cancel.is_cancelled() {
                        ScanCursor::next(id).save(sm).await?;
                    }
                    // At most one model request per run.
                    break;
                }
            }
        }
        ScanCursor::next(id).save(sm).await?;
    }
    Ok(counts)
}
