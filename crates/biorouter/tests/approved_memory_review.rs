biorouter::sandbox_this_test_binary!();

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use async_trait::async_trait;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::config::extensions::{try_set_extension, ExtensionEntry};
use biorouter::config::paths::Paths;
use biorouter::conversation::{message::Message, Conversation};
use biorouter::knowledge::{
    affiliation::CallerAffiliation, caller::KbCaller, service::KnowledgeService,
};
use biorouter::memory::{
    actions::{approve, dismiss, revoke, source_current},
    review::{Draft, DraftState, NewDraft, ScanClaim},
    scan_and_draft, Scope, Trigger,
};
use biorouter::model::ModelConfig;
use biorouter::privacy::{affiliation::InstitutionId, SessionClassification};
use biorouter::providers::{
    base::{Provider, ProviderMetadata, ProviderUsage, Usage},
    errors::ProviderError,
};
use biorouter::session::{SessionManager, SessionType};
use chrono::Utc;
use rmcp::model::Tool;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

const KB_ID: &str = "approved-memories";
const INSTITUTION: &str = "review-fixture-a";
const PROJECT_FACT: &str = "Label synthetic figures with letters.";
const PREFERENCE_FACT: &str = "Use ISO dates.";
const DISMISSED_FACT: &str = "Use fictional room numbers.";
const PRIVATE_FACT: &str = "Put synthetic samples in fixture tray violet.";
const STALE_FACT: &str = "Use the draft fixture label.";

async fn source(manager: &SessionManager, project: &Path) -> Result<String> {
    let session = manager
        .create_session(
            project.to_owned(),
            "Review fixture".into(),
            SessionType::User,
        )
        .await?;
    manager
        .add_message(&session.id, &Message::user().with_text("Synthetic source"))
        .await?;
    Ok(session.id)
}

async fn claim_scan(manager: &SessionManager, source_id: &str) -> Result<ScanClaim> {
    let revision = manager
        .memory_source_revision(source_id)
        .await?
        .context("missing source revision")?;
    manager
        .claim_memory_scan(source_id, revision)
        .await?
        .context("missing scan claim")
}

fn candidate(fact: &str, source_scope: &Scope, scope: Scope) -> NewDraft {
    NewDraft {
        fact: fact.into(),
        source_scope: source_scope.clone(),
        scope,
        classification: SessionClassification::Public,
        institution: None,
    }
}

async fn draft(manager: &SessionManager, fact: &str) -> Result<Draft> {
    manager
        .memory_drafts(None, 50)
        .await?
        .into_iter()
        .find(|draft| draft.fact == fact)
        .context("missing review draft")
}

async fn approved_facts(
    manager: &SessionManager,
    scope: Option<&Scope>,
) -> Result<BTreeSet<String>> {
    Ok(manager
        .list_approved_memories(scope, 50)
        .await?
        .into_iter()
        .map(|draft| draft.fact)
        .collect())
}

fn page(draft: &Draft) -> String {
    format!("knowledge/approved-memory-{}.md", draft.write_id)
}

fn page_body(fact: &str) -> String {
    format!("---\ntitle: Approved memory\ntype: note\n---\n\n{fact}\n")
}

#[derive(Default)]
struct MemorySuggestProvider(Mutex<Vec<String>>);

#[async_trait]
impl Provider for MemorySuggestProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "memory-suggestion-fixture"
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("fixture-model")
    }

    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        _system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        assert!(tools.is_empty());
        assert_eq!(messages.len(), 1);
        self.0.lock().unwrap().push(messages[0].as_concat_text());
        Ok((
            Message::assistant()
                .with_text(r#"{"facts":[{"fact":"Use fixture labels.","scope":"project"}]}"#),
            ProviderUsage::new("fixture-model".into(), Usage::default()),
        ))
    }
}

async fn long_idle_source_drafts(working_dir: &Path, sessions: &Path) -> Result<()> {
    let manager = SessionManager::new(sessions.to_owned());
    let source_id = source(&manager, working_dir).await?;
    let billing = manager
        .create_session(
            working_dir.to_owned(),
            "Fixture scan".into(),
            SessionType::Scheduled,
        )
        .await?;
    let provider = Arc::new(MemorySuggestProvider::default());
    let scan = || async {
        manager.set_memory_scan_cursor(None).await?;
        scan_and_draft(
            &manager,
            provider.clone(),
            Trigger::Nightly {
                session_id: billing.id.clone(),
            },
            CancellationToken::new(),
        )
        .await
    };

    let now = Utc::now().timestamp();
    let old = now - 4 * 60 * 60;
    let mut first = Message::user().with_text("First fixture request");
    first.created = old;
    let mut assistant = Message::assistant().with_text("assistant fixture ".repeat(128));
    assistant.created = old;
    let mut hidden_user = Message::user()
        .with_text("Hidden fixture request")
        .user_only();
    hidden_user.created = old;
    let mut recent = Message::assistant()
        .with_text("Recent assistant output")
        .agent_only();
    recent.created = now;
    let mut recent_users: Vec<_> = (1..10)
        .map(|i| {
            let mut message = Message::user().with_text(format!("Fixture request {i}"));
            message.created = old;
            message
        })
        .collect();

    // The recent row is out of insertion order. The oldest user text is
    // needed for eligibility and falls beyond the first page of user rows
    // and the last 1024 stored rows.
    let mut messages = vec![recent, first.clone()];
    messages.extend(std::iter::repeat_n(assistant, 1024));
    messages.extend(std::iter::repeat_n(hidden_user, 40));
    messages.append(&mut recent_users);
    manager
        .replace_conversation(&source_id, &Conversation::new_unvalidated(messages.clone()))
        .await?;
    assert_eq!(scan().await?.drafted, 0);
    assert!(provider.0.lock().unwrap().is_empty());

    messages.remove(0);
    messages[0] = first.clone().user_only();
    manager
        .replace_conversation(&source_id, &Conversation::new_unvalidated(messages.clone()))
        .await?;
    assert_eq!(scan().await?.drafted, 0);
    assert!(provider.0.lock().unwrap().is_empty());

    messages[0] = first;
    manager
        .replace_conversation(&source_id, &Conversation::new_unvalidated(messages))
        .await?;
    assert_eq!(scan().await?.drafted, 1);
    let captured = provider.0.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert!(captured[0].len() <= 12_000);
    let input: Vec<String> = serde_json::from_str(&captured[0])?;
    assert_eq!(input.len(), 10);
    assert_eq!(input[0], "First fixture request");
    assert_eq!(input[9], "Fixture request 9");
    Ok(())
}

#[tokio::test]
async fn reviewer_actions_keep_destinations_scoped_and_ratchet_knowledge_privacy() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let _env = env_lock::lock_env([(
        "BIOROUTER_PATH_ROOT",
        Some(
            fixture
                .path()
                .join("app")
                .to_str()
                .context("app root")?
                .to_owned(),
        ),
    )]);
    assert!(biorouter::config::Config::global_if_initialized().is_none());
    assert_eq!(Paths::config_dir(), fixture.path().join("app/config"));
    assert!(biorouter::privacy::privacy_tiers_enabled());
    try_set_extension(ExtensionEntry {
        enabled: true,
        config: ExtensionConfig::Builtin {
            name: "knowledge".into(),
            description: "Knowledge review fixture".into(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: vec![],
        },
    })?;

    let project = fixture.path().join("first/study");
    let other = fixture.path().join("second/study");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(&other)?;
    let project_scope = Scope::project(&project)?;
    let other_scope = Scope::project(&other)?;
    let manager = SessionManager::new(fixture.path().join("sessions"));
    let source_id = source(&manager, &project).await?;
    let claim = claim_scan(&manager, &source_id).await?;
    assert!(
        manager
            .publish_memory_scan(
                &claim,
                &[
                    candidate(PROJECT_FACT, &project_scope, project_scope.clone()),
                    candidate(PREFERENCE_FACT, &project_scope, Scope::User),
                    candidate(DISMISSED_FACT, &project_scope, project_scope.clone()),
                ],
            )
            .await?
    );

    let project_draft = draft(&manager, PROJECT_FACT).await?;
    let preference = draft(&manager, PREFERENCE_FACT).await?;
    let dismissed = draft(&manager, DISMISSED_FACT).await?;
    let review_root = Paths::config_dir().join("review-knowledge");
    let project_dir = project.canonicalize()?;
    let project_key = Sha256::digest(project_dir.as_os_str().as_encoded_bytes());
    let project_kb = KnowledgeService::new(
        review_root
            .join("projects")
            .join(format!("{project_key:x}")),
    );
    let preferences_kb = KnowledgeService::new(review_root.join("preferences"));
    let ordinary_kb = KnowledgeService::new_default()?;
    assert_eq!(project_draft.state, DraftState::Pending);
    assert!(source_current(&manager, &project_draft).await?);
    assert!(approved_facts(&manager, Some(&project_scope))
        .await?
        .is_empty());
    assert!(project_kb.list_bases()?.is_empty());
    assert!(preferences_kb.list_bases()?.is_empty());
    let export = manager.export_session(&source_id).await?;
    assert!(!export.contains(PROJECT_FACT));
    assert!(!export.contains(PREFERENCE_FACT));

    assert!(!approve(&manager, &project_draft.id, &Scope::User).await?);
    assert!(!approve(&manager, &project_draft.id, &other_scope).await?);
    assert!(!approve(&manager, &preference.id, &project_scope).await?);
    assert!(!revoke(&manager, &dismissed.id).await?);
    assert!(dismiss(&manager, &dismissed.id).await?);
    assert!(!approve(&manager, &dismissed.id, &project_scope).await?);
    assert!(project_kb.list_bases()?.is_empty());
    assert!(preferences_kb.list_bases()?.is_empty());

    assert!(approve(&manager, &project_draft.id, &project_scope).await?);
    assert!(approve(&manager, &preference.id, &Scope::User).await?);
    assert!(!dismiss(&manager, &project_draft.id).await?);
    assert_eq!(
        draft(&manager, PROJECT_FACT).await?.state,
        DraftState::Accepted
    );
    assert_eq!(
        approved_facts(&manager, Some(&project_scope)).await?,
        BTreeSet::from([PROJECT_FACT.to_owned(), PREFERENCE_FACT.to_owned()])
    );
    let user_facts = BTreeSet::from([PREFERENCE_FACT.to_owned()]);
    assert_eq!(
        approved_facts(&manager, Some(&other_scope)).await?,
        user_facts
    );
    assert_eq!(approved_facts(&manager, None).await?, user_facts);
    assert_eq!(
        project_kb.read_page(KB_ID, &page(&project_draft))?,
        page_body(PROJECT_FACT)
    );
    assert_eq!(
        preferences_kb.read_page(KB_ID, &page(&preference))?,
        page_body(PREFERENCE_FACT)
    );
    assert!(project_kb.read_page(KB_ID, &page(&preference)).is_err());
    assert!(project_kb.read_page(KB_ID, &page(&dismissed)).is_err());
    assert!(preferences_kb
        .read_page(KB_ID, &page(&project_draft))
        .is_err());
    assert!(ordinary_kb.list_bases()?.is_empty());

    let public = KbCaller::restricted();
    assert_eq!(
        project_kb.approved_page_classification(
            KB_ID,
            &page(&project_draft),
            &page_body(PROJECT_FACT),
            &public,
            "reader"
        )?,
        Some((false, BTreeSet::new()))
    );

    let stale_source = source(&manager, &project).await?;
    let stale_claim = claim_scan(&manager, &stale_source).await?;
    assert!(
        manager
            .publish_memory_scan(
                &stale_claim,
                &[candidate(STALE_FACT, &project_scope, project_scope.clone())],
            )
            .await?
    );
    let stale = draft(&manager, STALE_FACT).await?;
    manager
        .update(&stale_source)
        .raise_privacy(SessionClassification::Private, "fixture")
        .apply()
        .await?;
    assert!(!source_current(&manager, &stale).await?);
    assert!(!approve(&manager, &stale.id, &project_scope).await?);
    assert!(project_kb.read_page(KB_ID, &page(&stale)).is_err());

    let private_source = source(&manager, &project).await?;
    manager
        .update(&private_source)
        .raise_privacy(SessionClassification::Private, "fixture")
        .apply()
        .await?;
    manager
        .record_required_session_affiliation(&private_source, InstitutionId::new(INSTITUTION))
        .await?;
    let private_claim = claim_scan(&manager, &private_source).await?;
    let mut private = candidate(PRIVATE_FACT, &project_scope, project_scope.clone());
    private.institution = Some(InstitutionId::new(INSTITUTION));
    assert!(manager
        .publish_memory_scan(&private_claim, std::slice::from_ref(&private))
        .await
        .is_err());
    private.classification = SessionClassification::Private;
    assert!(
        manager
            .publish_memory_scan(&private_claim, &[private])
            .await?
    );
    let private = draft(&manager, PRIVATE_FACT).await?;
    assert!(approve(&manager, &private.id, &project_scope).await?);
    let matching = KbCaller::new(true, CallerAffiliation::Institution(INSTITUTION.into()));
    let foreign = KbCaller::new(
        true,
        CallerAffiliation::Institution("review-fixture-b".into()),
    );
    let private_body = page_body(PRIVATE_FACT);
    assert_eq!(
        project_kb.approved_page_classification(
            KB_ID,
            &page(&private),
            &private_body,
            &matching,
            "reader"
        )?,
        Some((true, BTreeSet::from([INSTITUTION.to_owned()])))
    );
    for denied in [&public, &foreign] {
        assert!(project_kb
            .approved_page_classification(KB_ID, &page(&private), &private_body, denied, "reader")?
            .is_none());
        assert!(!denied.can_reach(project_kb.root(), KB_ID));
    }
    assert!(public.can_reach(preferences_kb.root(), KB_ID));

    assert!(revoke(&manager, &private.id).await?);
    assert!(!revoke(&manager, &private.id).await?);
    assert_eq!(
        manager
            .memory_draft(&private.id)
            .await?
            .context("missing revoked row")?
            .state,
        DraftState::Revoked
    );
    assert!(project_kb.read_page(KB_ID, &page(&private)).is_err());
    assert!(!approved_facts(&manager, Some(&project_scope))
        .await?
        .contains(PRIVATE_FACT));
    assert!(!public.can_reach(project_kb.root(), KB_ID));
    assert!(matching.can_reach(project_kb.root(), KB_ID));
    long_idle_source_drafts(&project, &fixture.path().join("long-sessions")).await?;
    Ok(())
}
