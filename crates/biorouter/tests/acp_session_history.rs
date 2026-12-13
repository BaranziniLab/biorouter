use anyhow::Result;
use biorouter::conversation::message::Message;
use biorouter::dictation::suggestion_scan::{
    mark_not_learnable, row_may_be_scanned, NotLearnable, NotLearnableReason,
};
use biorouter::privacy::SessionClassification;
use biorouter::session::{
    AcpOrigin, ExtensionState, Session, SessionManager, SessionOrigin, SessionType,
};
use chrono::Utc;

biorouter::keep_this_test_binary_off_the_os_credential_store!();

fn origin(project: &str) -> AcpOrigin {
    AcpOrigin {
        client: "Explorer".into(),
        project_id: Some(project.into()),
        project_name: Some(format!("Project {project}")),
    }
}

#[tokio::test]
async fn acp_rename_survives_restart_and_late_naming_without_a_dictionary_marker() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sm = SessionManager::new_ephemeral(root.path().into());
    let chat = sm
        .create_acp_session(root.path().into(), "Explorer".into(), origin("A"))
        .await?;
    assert_eq!(chat.acp, Some(origin("A")));
    sm.add_message(&chat.id, &Message::user().with_text("setup instructions"))
        .await?;
    assert_eq!(
        sm.suggest_acp_title(&chat.id, "Question").await?.as_deref(),
        Some("Question")
    );
    sm.update(&chat.id)
        .system_generated_name("Setup instructions")
        .apply()
        .await?;
    assert_eq!(sm.get_session(&chat.id, false).await?.name, "Question");
    sm.update(&chat.id)
        .user_provided_name("Desktop")
        .apply()
        .await?;
    assert!(sm.suggest_acp_title(&chat.id, "Late").await?.is_none());
    assert!(sm.set_acp_title(&chat.id, "  ").await.is_err());
    assert_eq!(sm.get_session(&chat.id, false).await?.name, "Desktop");
    assert_eq!(sm.set_acp_title(&chat.id, " Manual ").await?, "Manual");
    assert!(sm.suggest_acp_title(&chat.id, "Late").await?.is_none());
    sm.update(&chat.id)
        .system_generated_name("Late")
        .apply()
        .await?;
    sm.close().await;
    let sm = SessionManager::new_ephemeral(root.path().into());
    let reopened = sm.get_session(&chat.id, true).await?;
    assert_eq!(reopened.name, "Manual");
    assert!(reopened.user_set_name);
    assert_eq!(reopened.acp, Some(origin("A")));
    assert!(!row_may_be_scanned(&reopened, Utc::now()));

    let exported = sm.export_session(&chat.id).await?;
    let exported_chat: Session = serde_json::from_str(&exported)?;
    assert_eq!(exported_chat.acp, Some(origin("A")));
    let imported = sm.import_session(&exported).await?;
    assert!(imported.acp.is_none());
    assert!(sm.set_acp_title(&imported.id, "Other").await.is_err());
    let read_back = sm.get_session(&imported.id, false).await?;
    assert_eq!(read_back.privacy_tier, SessionClassification::Private);
    assert_eq!(
        NotLearnable::from_extension_data(&read_back.extension_data).map(|mark| mark.reason),
        Some(NotLearnableReason::Acp)
    );
    let copy = sm.copy_session(&chat.id, "Local copy".into()).await?;
    assert!(copy.acp.is_none());
    assert!(!row_may_be_scanned(&copy, Utc::now()));
    Ok(())
}

#[tokio::test]
async fn both_pages_and_counts_filter_before_the_limit_without_guessing_origin() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sm = SessionManager::new(root.path().into());
    let message = Message::user().with_text("hello");
    let mut ids = Vec::new();
    for project in ["A", "B", "empty"] {
        let chat = sm
            .create_acp_session(root.path().into(), "Explorer".into(), origin(project))
            .await?;
        if project != "empty" {
            sm.add_message(&chat.id, &message).await?;
            ids.push(chat.id);
        }
    }
    let regular = sm
        .create_session(root.path().into(), "ACP Session".into(), SessionType::User)
        .await?;
    mark_not_learnable(&sm, &regular.id, NotLearnableReason::Acp).await;
    sm.add_message(&regular.id, &message).await?;
    assert!(sm.set_acp_title(&regular.id, "Other").await.is_err());

    let types = [SessionType::User];
    let regular_page = sm
        .list_sessions_page_filtered(&types, 1, None, false, &[], SessionOrigin::Regular)
        .await?;
    assert_eq!(regular_page[0].session.id, regular.id);
    assert!(regular_page[0].session.acp.is_none());
    let sidebar = sm
        .list_session_summaries_page_filtered(
            1,
            None,
            false,
            false,
            false,
            &[],
            SessionOrigin::Regular,
        )
        .await?;
    assert_eq!(sidebar[0].summary.id, regular.id);
    let acp = sm
        .list_session_summaries_page_filtered(1, None, false, false, false, &[], SessionOrigin::Acp)
        .await?;
    let next = sm
        .list_sessions_page_filtered(
            &types,
            1,
            Some(&acp[0].cursor),
            false,
            &[],
            SessionOrigin::Acp,
        )
        .await?;
    let mut projects = [
        acp[0].summary.acp.as_ref().unwrap(),
        next[0].session.acp.as_ref().unwrap(),
    ];
    projects.sort_by(|a, b| a.project_id.cmp(&b.project_id));
    assert_eq!(projects, [&origin("A"), &origin("B")]);
    assert_eq!(
        sm.count_sessions_filtered(&types, false, false, &[], SessionOrigin::Acp)
            .await?,
        2
    );
    sm.update(&ids[0])
        .raise_privacy(SessionClassification::Private, "turn:test")
        .apply()
        .await?;
    assert_eq!(
        sm.count_sessions_filtered(&types, false, true, &ids[1..], SessionOrigin::Acp)
            .await?,
        0
    );
    Ok(())
}
