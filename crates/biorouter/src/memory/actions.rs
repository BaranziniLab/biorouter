use std::path::PathBuf;

use anyhow::Result;

use super::{
    approved,
    promote::source_metadata,
    review::{Draft, DraftState},
    Scope,
};
use crate::config::{extensions::is_extension_enabled, paths::Paths};
use crate::privacy::affiliation::{caller_affiliation, InstitutionId, ModelAffiliation};
use crate::privacy::SessionClassification;
use crate::session::session_manager::SessionManager;

fn destination(source: &Scope, stored: &Scope, reviewed: &Scope) -> Option<&'static str> {
    if stored != reviewed {
        return None;
    }
    match stored {
        Scope::User => Some("preferences"),
        Scope::Project(_) if stored == source => Some("project"),
        Scope::Project(_) => None,
    }
}

fn classification_current(
    captured_tier: SessionClassification,
    captured_institution: Option<InstitutionId>,
    tier: SessionClassification,
    institution: Option<InstitutionId>,
) -> bool {
    captured_tier == tier && captured_institution == institution
}

/// Revalidate the source metadata of a candidate returned by the review store.
pub async fn source_current(sm: &SessionManager, draft: &Draft) -> Result<bool> {
    if current_source_directory(sm, draft).await?.is_none() {
        return Ok(false);
    }
    match draft.state {
        DraftState::Pending | DraftState::Approving => revision_current(sm, draft).await,
        DraftState::Accepted | DraftState::Revoking => Ok(sm
            .memory_source_revision(&draft.source_id)
            .await?
            .is_some_and(|revision| revision.retains(&draft.revision))),
        DraftState::Dismissed | DraftState::Revoked => Ok(false),
    }
}

async fn current_source_directory(sm: &SessionManager, draft: &Draft) -> Result<Option<PathBuf>> {
    let Some((session, source_scope, institution)) = source_metadata(sm, &draft.source_id).await?
    else {
        return Ok(None);
    };

    let current = source_scope == draft.source_scope
        && classification_current(
            draft.classification,
            draft.institution,
            session.privacy_tier,
            institution,
        );
    Ok(current.then_some(session.working_dir))
}

async fn revision_current(sm: &SessionManager, draft: &Draft) -> Result<bool> {
    Ok(sm.memory_source_revision(&draft.source_id).await?.as_ref() == Some(&draft.revision))
}

/// Approve the immutable candidate the person reviewed, using its source classification.
pub async fn approve(sm: &SessionManager, id: &str, scope: &Scope) -> Result<bool> {
    let Some(draft) = sm.memory_draft(id).await? else {
        return Ok(false);
    };
    let Some(destination) = destination(&draft.source_scope, &draft.scope, scope) else {
        return Ok(false);
    };
    let Some(source_directory) = current_source_directory(sm, &draft).await? else {
        return Ok(false);
    };
    if !revision_current(sm, &draft).await? {
        return Ok(false);
    }
    let Some(claim) = sm.claim_memory_approval(&draft, destination).await? else {
        return Ok(false);
    };
    let write_id = claim.write_id.clone();
    sm.commit_memory_approval(&claim, move || {
        anyhow::ensure!(is_extension_enabled("knowledge"), "Knowledge is disabled");
        anyhow::ensure!(
            Scope::project(&source_directory)? == draft.source_scope,
            "The source project directory has changed"
        );
        approved::write(
            &Paths::config_dir(),
            &draft.scope,
            &write_id,
            &draft.fact,
            draft.classification == SessionClassification::Private,
            &caller_affiliation(Some(
                draft
                    .institution
                    .map_or(ModelAffiliation::Local, ModelAffiliation::institution),
            )),
        )
    })
    .await
}

/// Dismiss an immutable candidate from the review queue.
pub async fn dismiss(sm: &SessionManager, id: &str) -> Result<bool> {
    let Some(draft) = sm.memory_draft(id).await? else {
        return Ok(false);
    };
    sm.dismiss_memory_draft(&draft).await
}

/// Hide an accepted memory and remove its matching Knowledge page.
pub async fn revoke(sm: &SessionManager, id: &str) -> Result<bool> {
    let Some(draft) = sm.memory_draft(id).await? else {
        return Ok(false);
    };
    let Some(write_id) = sm.revoke_memory(&draft).await? else {
        return Ok(false);
    };
    let scope = draft.scope.clone();
    let fact = draft.fact.clone();
    tokio::task::spawn_blocking(move || {
        approved::revoke(&Paths::config_dir(), &scope, &write_id, &fact)
    })
    .await??;
    sm.finish_memory_revocation(&draft).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_requires_the_reviewed_scope() {
        let source = Scope::Project("/project/a".into());
        let other = Scope::Project("/project/b".into());
        assert_eq!(destination(&source, &source, &source), Some("project"));
        assert_eq!(destination(&source, &source, &other), None);
        assert_eq!(destination(&source, &source, &Scope::User), None);
        assert_eq!(destination(&source, &other, &other), None);
        assert_eq!(
            destination(&source, &Scope::User, &Scope::User),
            Some("preferences")
        );
    }

    #[test]
    fn approval_checks_classification_and_institution_independently() {
        let institution = InstitutionId::new("institution-a");
        let other = InstitutionId::new("institution-b");
        assert!(classification_current(
            SessionClassification::Private,
            Some(institution),
            SessionClassification::Private,
            Some(institution),
        ));
        assert!(!classification_current(
            SessionClassification::Public,
            Some(institution),
            SessionClassification::Private,
            Some(institution),
        ));
        assert!(!classification_current(
            SessionClassification::Private,
            Some(institution),
            SessionClassification::Private,
            Some(other),
        ));
    }
}
