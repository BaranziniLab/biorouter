use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use rmcp::model::Tool;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use super::types::SharedProvider;
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::privacy::{self, SessionClassification};
use crate::providers::base::{Provider, Usage};
use crate::providers::formats::anthropic::create_request;
use crate::providers::pricing::resolved_provider_model_pricing;
use crate::session::session_manager::{side_usage, SessionManager};

const TICK: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(240);

static KEEPERS: LazyLock<Mutex<HashMap<String, Arc<CancellationToken>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) struct Chat {
    pub session_id: String,
    pub manager: Arc<SessionManager>,
    pub slot: SharedProvider,
    pub turn: Option<CancellationToken>,
}

pub(super) struct Request {
    chat: Chat,
    replacement: Arc<CancellationToken>,
    replay: Option<Replay>,
}

struct Replay {
    incarnation: i64,
    serving: Arc<dyn Provider>,
    config: ModelConfig,
    system: String,
    messages: Vec<Message>,
    tools: Vec<Tool>,
}

pub(super) async fn begin_cache_request(
    chat: Chat,
    serving: Arc<dyn Provider>,
    mut config: ModelConfig,
    system: &str,
    messages: &[Message],
    tools: &[Tool],
) -> Request {
    let replacement = Arc::new(CancellationToken::new());
    {
        let mut keepers = KEEPERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = keepers.insert(chat.session_id.clone(), Arc::clone(&replacement)) {
            previous.cancel();
        }
    }

    let eligible = serving.get_name() == "anthropic"
        && serving.computer_use_destination().as_deref() == Some("https://api.anthropic.com")
        && config.model_name.starts_with("claude-")
        && !serving.uses_tool_bridge()
        && !config.toolshim
        && chat.turn.is_some();
    let replay = if eligible {
        chat.manager
            .session_incarnation(&chat.session_id)
            .await
            .ok()
            .flatten()
            .map(|incarnation| {
                config.max_tokens = Some(0);
                Replay {
                    incarnation,
                    serving,
                    config,
                    system: system.to_owned(),
                    messages: messages.to_vec(),
                    tools: tools.to_vec(),
                }
            })
    } else {
        None
    };
    Request {
        chat,
        replacement,
        replay,
    }
}

impl Request {
    pub(super) fn finished(mut self, usage: Usage) {
        if cached_tokens(&usage) > 0 {
            if let Some(replay) = self.replay.take() {
                tokio::spawn(self.keep_warm(replay, usage, Instant::now()));
            }
        }
    }

    fn turn_active(&self) -> bool {
        crate::workspace_services::get()
            .is_some_and(|services| services.is_turn_active(&self.chat.session_id))
    }

    fn has_work(&self) -> bool {
        biorouter_mcp::active_work::active_work()
            .list()
            .iter()
            .any(|item| item.session_id.as_deref() == Some(self.chat.session_id.as_str()))
    }

    fn waiting_now(&self, active: bool) -> bool {
        let stopped = self
            .chat
            .turn
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled);
        waiting(active, stopped, self.has_work())
    }

    async fn admitted(&self, replay: &Replay) -> Option<()> {
        let id = &self.chat.session_id;
        let limit = super::usage_limit::check(&self.chat.manager, id)
            .await
            .ok()?;
        if limit.reached.is_some() {
            return None;
        }
        crate::crew::manager()
            .ok()?
            .check_provider_dispatch(id, replay.serving.as_ref())
            .await
            .ok()?;
        let slot = self.chat.slot.lock().await;
        let classification =
            current_classification(&self.chat.manager, id, replay.incarnation).await?;
        slot_admits(
            slot.as_ref(),
            &replay.serving,
            privacy::privacy_tiers_enabled(),
            classification,
        )
        .then_some(())
    }

    async fn keep_warm(self, replay: Replay, usage: Usage, ended: Instant) {
        let mut creating = self.chat.turn.clone();
        let worker = self.refresh_until_done(&replay, usage, ended);
        tokio::pin!(worker);
        loop {
            tokio::select! {
                biased;
                () = self.replacement.cancelled() => return,
                () = async {
                    if let Some(token) = creating.as_ref() {
                        token.cancelled().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if self.turn_active() {
                        return;
                    }
                    creating = None;
                }
                () = &mut worker => return,
            }
        }
    }

    async fn refresh_until_done(&self, replay: &Replay, usage: Usage, ended: Instant) {
        let Some(pricing) =
            resolved_provider_model_pricing(replay.serving.get_name(), &replay.config.model_name)
                .await
        else {
            return;
        };
        let Some(read) = pricing.cache_read_cost else {
            return;
        };
        let uncached = pricing.cache_write_cost.unwrap_or(pricing.input_token_cost);
        let cached = f64::from(cached_tokens(&usage));
        let tail = f64::from(usage.input_tokens.unwrap_or(0).max(0)) * pricing.input_token_cost;
        let mut remaining_savings = (uncached - read) * cached;
        let mut budget = refresh_budget(uncached, read);
        let mut next_refresh = ended + IDLE;
        let mut ticks = tokio::time::interval_at(ended + TICK, TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut previous_turn_ended = false;
        while budget > 0 && cached * read + tail <= remaining_savings {
            ticks.tick().await;
            let active = self.turn_active();
            if !self.waiting_now(active) || (active && previous_turn_ended) {
                return;
            }
            previous_turn_ended |= !active;
            if Instant::now() < next_refresh {
                continue;
            }

            // The legacy budgeted encoder can raise even an explicit zero output cap.
            let zero_output = create_request(
                &replay.config,
                &replay.system,
                &replay.messages,
                &replay.tools,
            )
            .is_ok_and(|payload| payload["max_tokens"].as_i64() == Some(0));
            if !zero_output
                || !matches!(
                    tokio::time::timeout(TICK, self.admitted(replay)).await,
                    Ok(Some(()))
                )
            {
                return;
            }
            let active = self.turn_active();
            if !self.waiting_now(active) || (active && previous_turn_ended) {
                return;
            }
            let request = crate::session_context::SESSION_ID.scope(
                Some(self.chat.session_id.clone()),
                replay.serving.complete_with_model(
                    &replay.config,
                    &replay.system,
                    &replay.messages,
                    &replay.tools,
                ),
            );
            let Ok(Ok((_, refresh))) = tokio::time::timeout(TICK, request).await else {
                return;
            };
            let manager = Arc::clone(&self.chat.manager);
            let id = self.chat.session_id.clone();
            let provider_name = replay.serving.get_name().to_owned();
            let reported = refresh.usage;
            let incarnation = replay.incarnation;
            // Once usage has arrived, bill it even if a newer request stops this keeper.
            let recorded = tokio::spawn(async move {
                if manager.session_incarnation(&id).await? != Some(incarnation) {
                    return Ok(false);
                }
                side_usage::record_with(
                    &manager,
                    &id,
                    side_usage::SideCall::CacheRefresh,
                    &provider_name,
                    &refresh,
                )
                .await
            })
            .await;
            if !matches!(recorded, Ok(Ok(true))) || !refresh_succeeded(Some(&reported)) {
                return;
            }
            remaining_savings -= f64::from(reported.cache_read_input_tokens.unwrap_or(0)) * read
                + f64::from(reported.input_tokens.unwrap_or(0)) * pricing.input_token_cost
                + f64::from(reported.cache_creation_input_tokens.unwrap_or(0)) * uncached
                + f64::from(reported.output_tokens.unwrap_or(0)) * pricing.output_token_cost;
            budget -= 1;
            next_refresh = Instant::now() + IDLE;
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        let mut keepers = KEEPERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if keepers
            .get(&self.chat.session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.replacement))
        {
            keepers.remove(&self.chat.session_id);
        }
    }
}

async fn current_classification(
    manager: &SessionManager,
    id: &str,
    incarnation: i64,
) -> Option<SessionClassification> {
    let facts = manager.dictation_session_facts(id).await.ok().flatten()?;
    (facts.incarnation == incarnation).then_some(facts.tier)
}

fn slot_admits(
    bound: Option<&Arc<dyn Provider>>,
    serving: &Arc<dyn Provider>,
    tiers_enabled: bool,
    classification: SessionClassification,
) -> bool {
    bound.is_some_and(|bound| {
        Arc::ptr_eq(bound, serving)
            && (!tiers_enabled || privacy::bind_allowed(bound.tier(), classification))
    })
}

fn waiting(active: bool, cancelled: bool, has_work: bool) -> bool {
    if active {
        !cancelled
    } else {
        has_work
    }
}

fn refresh_budget(uncached: f64, read: f64) -> usize {
    if !uncached.is_finite() || !read.is_finite() || read <= 0.0 {
        return 0;
    }
    ((uncached - read) / read).floor() as usize
}

fn cached_tokens(usage: &Usage) -> i32 {
    usage
        .cache_read_input_tokens
        .unwrap_or(0)
        .saturating_add(usage.cache_creation_input_tokens.unwrap_or(0))
}

fn refresh_succeeded(usage: Option<&Usage>) -> bool {
    usage.is_some_and(|usage| {
        usage.cache_read_input_tokens.unwrap_or(0) > 0
            && usage
                .output_tokens
                .is_some_and(|count| (0..=16).contains(&count))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_budget_never_exceeds_the_rewrite_it_saves() {
        assert_eq!(refresh_budget(1.25, 0.1), 11);
        assert_eq!(refresh_budget(1.0, 0.1), 9);
        assert_eq!(refresh_budget(0.1, 0.1), 0);
        assert_eq!(refresh_budget(1.0, 0.0), 0);
    }

    #[test]
    fn no_refresh_without_cache_pricing_or_cache_tokens() {
        assert_eq!(refresh_budget(1.0, f64::NAN), 0);
        assert_eq!(cached_tokens(&Usage::default()), 0);
        let cached = Usage::default().with_cache(None, Some(500));
        assert_eq!(cached_tokens(&cached), 500);
    }

    #[test]
    fn stops_when_a_refresh_reads_no_cache_errors_or_writes_too_many_tokens() {
        let mut usage = Usage::new(Some(10), Some(16), Some(126)).with_cache(Some(100), None);
        assert!(refresh_succeeded(Some(&usage)));
        usage.output_tokens = Some(17);
        assert!(!refresh_succeeded(Some(&usage)));
        usage.output_tokens = Some(0);
        usage.cache_read_input_tokens = None;
        assert!(!refresh_succeeded(Some(&usage)));
        assert!(!refresh_succeeded(None));
    }

    struct PublicProvider(u8);

    #[async_trait::async_trait]
    impl Provider for PublicProvider {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            match self.0 {
                0 => "test-public",
                _ => unreachable!(),
            }
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new("test-model").unwrap()
        }

        async fn complete_with_model(
            &self,
            _: &ModelConfig,
            _: &str,
            _: &[Message],
            _: &[Tool],
        ) -> Result<
            (Message, crate::providers::base::ProviderUsage),
            crate::providers::errors::ProviderError,
        > {
            unreachable!("admission tests never send a request")
        }
    }

    #[test]
    fn gate_b_prime_refuses_a_refresh_for_a_chat_classified_above_its_provider() {
        let serving: Arc<dyn Provider> = Arc::new(PublicProvider(0));
        assert!(!slot_admits(
            Some(&serving),
            &serving,
            true,
            SessionClassification::Private
        ));
        assert!(slot_admits(
            Some(&serving),
            &serving,
            false,
            SessionClassification::Private
        ));
    }

    #[test]
    fn stops_when_the_provider_slot_changes() {
        let serving: Arc<dyn Provider> = Arc::new(PublicProvider(0));
        let replacement: Arc<dyn Provider> = Arc::new(PublicProvider(0));
        assert!(slot_admits(
            Some(&serving),
            &serving,
            true,
            SessionClassification::Public
        ));
        assert!(!slot_admits(
            Some(&replacement),
            &serving,
            true,
            SessionClassification::Public
        ));
        assert!(!slot_admits(
            None,
            &serving,
            true,
            SessionClassification::Public
        ));
    }

    #[tokio::test]
    async fn a_deleted_or_reissued_session_cannot_reuse_the_keepers_request() {
        use crate::session::SessionType;

        let temp = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(temp.path().to_path_buf());
        let create = async || {
            manager
                .create_session(temp.path().to_path_buf(), "cache".into(), SessionType::User)
                .await
                .unwrap()
        };
        let original = create().await;
        let incarnation = manager
            .session_incarnation(&original.id)
            .await
            .unwrap()
            .unwrap();
        assert!(current_classification(&manager, &original.id, incarnation)
            .await
            .is_some());

        manager.delete_session(&original.id).await.unwrap();
        assert!(current_classification(&manager, &original.id, incarnation)
            .await
            .is_none());

        manager.forget_minted_session_ids_for_test().await.unwrap();
        assert_eq!(create().await.id, original.id);
        let replaced = manager
            .session_incarnation(&original.id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(replaced, incarnation);
        assert!(current_classification(&manager, &original.id, incarnation)
            .await
            .is_none());
        assert!(current_classification(&manager, &original.id, replaced)
            .await
            .is_some());
    }

    #[tokio::test]
    async fn a_new_request_cancels_the_previous_keeper() {
        let temp = tempfile::tempdir().unwrap();
        let manager = Arc::new(SessionManager::new(temp.path().to_path_buf()));
        let serving: Arc<dyn Provider> = Arc::new(PublicProvider(0));
        let slot = Arc::new(tokio::sync::Mutex::new(Some(Arc::clone(&serving))));
        let begin = async || {
            begin_cache_request(
                Chat {
                    session_id: "keepalive-replacement-test".into(),
                    manager: Arc::clone(&manager),
                    slot: Arc::clone(&slot),
                    turn: Some(CancellationToken::new()),
                },
                Arc::clone(&serving),
                serving.get_model_config(),
                "",
                &[],
                &[],
            )
            .await
        };
        let first = begin().await;
        assert!(first.replay.is_none());
        let replacement = begin().await;
        assert!(first.replacement.is_cancelled());
        drop(first);
        let newest = begin().await;
        assert!(replacement.replacement.is_cancelled());
        assert!(!newest.replacement.is_cancelled());
    }

    #[test]
    fn a_normal_turn_end_with_running_jobs_keeps_refreshing() {
        assert!(waiting(false, true, true));
        assert!(waiting(true, false, false));
        assert!(!waiting(true, true, true));
        assert!(!waiting(false, true, false));
    }
}
