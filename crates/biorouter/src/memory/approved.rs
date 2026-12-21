use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Result};
use biorouter_mcp::knowledge::{
    affiliation::CallerAffiliation,
    caller::KbCaller,
    service::{KnowledgeService, APPROVED_KB_ID},
    types::KbFormat,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::Scope;

fn destination(config_dir: &Path, scope: &Scope) -> PathBuf {
    let root = config_dir.join("review-knowledge");
    match scope {
        Scope::User => root.join("preferences"),
        Scope::Project(project) => {
            let project_key = Sha256::digest(project.as_os_str().as_encoded_bytes());
            root.join("projects").join(format!("{project_key:x}"))
        }
    }
}

fn page_path(write_id: &str) -> Result<String> {
    let id = Uuid::parse_str(write_id)?;
    Ok(format!("knowledge/approved-memory-{id}.md"))
}

fn page_body(fact: &str) -> String {
    format!("---\ntitle: Approved memory\ntype: note\n---\n\n{fact}\n")
}

fn check_project(scope: &Scope) -> Result<()> {
    if let Scope::Project(project) = scope {
        ensure!(
            project.is_dir() && project.canonicalize()? == *project,
            "the approved project directory has changed"
        );
    }
    Ok(())
}

fn check_destination_root(config_dir: &Path, root: &Path) -> Result<()> {
    let relative = root.strip_prefix(config_dir)?;
    let mut current = config_dir.to_path_buf();
    for part in relative.components() {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => ensure!(meta.is_dir(), "approved Knowledge path is not a directory"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn write(
    config_dir: &Path,
    scope: &Scope,
    write_id: &str,
    fact: &str,
    is_private: bool,
    affiliation: &CallerAffiliation,
) -> Result<()> {
    check_project(scope)?;
    let path = page_path(write_id)?;
    let root = destination(config_dir, scope);
    check_destination_root(config_dir, &root)?;
    let service = KnowledgeService::new(root);
    if !service.root().join(APPROVED_KB_ID).try_exists()? {
        let created = service.create_base_as(
            APPROVED_KB_ID,
            "Approved memories",
            None,
            KbFormat::Okf,
            is_private,
            affiliation,
        );
        if !service.root().join(APPROVED_KB_ID).try_exists()? {
            created?;
        }
    }
    let source = KbCaller::new(is_private, affiliation.clone());
    service.write_approved_page(APPROVED_KB_ID, &path, &page_body(fact), &source)
}

pub(super) fn classification(
    config_dir: &Path,
    scope: &Scope,
    write_id: &str,
    fact: &str,
    caller: &KbCaller,
    session_id: &str,
) -> Result<Option<(bool, BTreeSet<String>)>> {
    check_project(scope)?;
    let root = destination(config_dir, scope);
    check_destination_root(config_dir, &root)?;
    if !root.join(APPROVED_KB_ID).try_exists()? {
        return Ok(None);
    }
    let service = KnowledgeService::new(root);
    service.approved_page_classification(
        APPROVED_KB_ID,
        &page_path(write_id)?,
        &page_body(fact),
        caller,
        session_id,
    )
}

pub(super) fn revoke(config_dir: &Path, scope: &Scope, write_id: &str, fact: &str) -> Result<()> {
    let root = destination(config_dir, scope);
    check_destination_root(config_dir, &root)?;
    if !root.join(APPROVED_KB_ID).try_exists()? {
        return Ok(());
    }
    KnowledgeService::new(root).remove_approved_page(
        APPROVED_KB_ID,
        &page_path(write_id)?,
        &page_body(fact),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::soul::SOUL_KB_ID;
    use biorouter_mcp::knowledge::paths;

    fn visible(
        config_dir: &Path,
        scope: &Scope,
        write_id: &str,
        fact: &str,
        caller: &KbCaller,
        session_id: &str,
    ) -> Result<bool> {
        Ok(classification(config_dir, scope, write_id, fact, caller, session_id)?.is_some())
    }

    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const FACT: &str = "Prefers a concise summary.";

    #[test]
    fn approval_is_classified_idempotent_and_bound_to_the_current_page() -> Result<()> {
        let config = tempfile::tempdir()?;
        let global = KnowledgeService::new(paths::knowledge_root_in(config.path()));
        global.create_base(SOUL_KB_ID, "Soul", None)?;
        let institution = CallerAffiliation::Institution("institution-a".into());
        let caller = KbCaller::new(true, institution.clone());
        let scope = Scope::User;
        for _ in 0..2 {
            write(config.path(), &scope, ID, FACT, true, &institution)?;
        }
        assert_eq!(global.list_bases()?.len(), 1);
        let path = page_path(ID)?;
        assert!(global.read_page(SOUL_KB_ID, &path).is_err());
        assert!(global.read_page(APPROVED_KB_ID, &path).is_err());
        let svc = KnowledgeService::new(destination(config.path(), &scope));
        assert_eq!(svc.list_history(APPROVED_KB_ID, 10)?.len(), 2);
        assert!(visible(config.path(), &scope, ID, FACT, &caller, "reader")?);
        assert!(!visible(
            config.path(),
            &scope,
            ID,
            FACT,
            &KbCaller::restricted(),
            "reader"
        )?);
        let other = KbCaller::new(true, CallerAffiliation::Institution("institution-b".into()));
        assert!(!visible(config.path(), &scope, ID, FACT, &other, "reader")?);
        assert!(write(config.path(), &scope, ID, "Different.", true, &institution).is_err());

        svc.set_hidden_for_session("reader", &[APPROVED_KB_ID.to_string()])?;
        assert!(!visible(
            config.path(),
            &scope,
            ID,
            FACT,
            &caller,
            "reader"
        )?);
        svc.clear_hidden_for_session("reader")?;
        let page_path = page_path(ID)?;
        let base = svc.root().join(APPROVED_KB_ID);
        std::fs::write(base.join(page_path), "A local edit")?;
        assert!(!visible(
            config.path(),
            &scope,
            ID,
            FACT,
            &caller,
            "reader"
        )?);
        revoke(config.path(), &scope, ID, FACT)?;
        assert_eq!(
            svc.read_page(APPROVED_KB_ID, &super::page_path(ID)?)?,
            "A local edit"
        );
        std::fs::write(base.join(super::page_path(ID)?), page_body(FACT))?;
        revoke(config.path(), &scope, ID, FACT)?;
        revoke(config.path(), &scope, ID, FACT)?;
        assert!(!visible(
            config.path(),
            &scope,
            ID,
            FACT,
            &caller,
            "reader"
        )?);
        Ok(())
    }

    #[test]
    fn approved_project_memory_keeps_its_full_identity_under_unicode_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = temp.path().join("研究🧬".repeat(18));
        std::fs::create_dir(&project)?;
        let scope = Scope::project(&project)?;
        let config = temp.path().join("設定🧬").join("config");
        let digest = Sha256::digest(project.canonicalize()?.as_os_str().as_encoded_bytes());
        let base = config
            .join("review-knowledge/projects")
            .join(format!("{digest:x}"))
            .join("approved-memories");
        let caller = KbCaller::restricted();
        write(&config, &scope, ID, FACT, false, caller.affiliation())?;
        assert!(base.join(".git").is_dir());
        let page = base.join(page_path(ID)?);
        assert_eq!(std::fs::read_to_string(&page)?, page_body(FACT));
        assert!(visible(&config, &scope, ID, FACT, &caller, "reader")?);
        revoke(&config, &scope, ID, FACT)?;
        assert!(!page.try_exists()?);
        assert!(!visible(&config, &scope, ID, FACT, &caller, "reader")?);
        Ok(())
    }

    #[test]
    fn projects_with_equal_basenames_use_separate_knowledge_roots() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("one/study");
        let second = temp.path().join("two/study");
        std::fs::create_dir_all(&first)?;
        std::fs::create_dir_all(&second)?;
        let first = Scope::project(&first)?;
        let second = Scope::project(&second)?;
        let config = temp.path().join("config");
        let caller = KbCaller::restricted();
        write(&config, &first, ID, FACT, false, caller.affiliation())?;
        assert!(visible(&config, &first, ID, FACT, &caller, "reader")?);
        assert!(!visible(&config, &second, ID, FACT, &caller, "reader")?);
        let global = KnowledgeService::new(paths::knowledge_root_in(&config));
        assert!(global.list_bases()?.is_empty());
        assert!(global.read_page(APPROVED_KB_ID, &page_path(ID)?).is_err());
        Ok(())
    }
}
