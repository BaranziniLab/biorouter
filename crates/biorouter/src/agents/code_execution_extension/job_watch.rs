//! Where `watch_job` can be used. It ends the model's turn, and the app or the daemon resumes the
//! chat when the job finishes. An ACP connection has no such resume, so there the tool is not
//! offered and no other text advises it.
//!
//! `start_transfer` is not offered there either. Before each page a transfer looks up its chat in
//! the daemon's `AgentManager`, which holds no ACP chat, so it would end before the first one.

use rmcp::model::Tool;

pub(super) const WATCH_JOB: &str = "watch_job";
const START_TRANSFER: &str = "start_transfer";

/// Each piece of advice to watch a job, and what an ACP chat reads in its place.
const ADVICE: &[(&str, &str)] = &[
    (" to wait, or watch_job for other tools' jobs.", " to wait."),
    (
        "For other tools' jobs that take longer, use code_execution__watch_job.",
        "To wait longer, call it again.",
    ),
    (
        "For a job that may\nrun longer than a few minutes, call watch_job and end your turn: the chat resumes by itself.",
        "For a longer\njob, call wait_for again, or end your turn and tell the user that the job still runs.",
    ),
    (
        "for a longer wait, use watch_job()",
        "for a longer wait, end this script and call wait_for again",
    ),
    (
        "or code_execution__watch_job and end your turn to be woken when it finishes (no model turn until then).",
        "or end your turn and tell the user that the job still runs.",
    ),
    (
        "For a job that may take more than a few minutes, call code_execution__watch_job and end your turn: this chat resumes by itself when the job finishes.",
        "For a longer job, end your turn and tell the user that the job still runs.",
    ),
];

pub(super) fn offered() -> bool {
    !crate::user_surface::host_is_acp()
}

/// `text` as this process's chats read it.
pub(crate) fn advice(text: String) -> String {
    if offered() {
        text
    } else {
        without(&text)
    }
}

/// The tools as this process's chats are offered them.
pub(super) fn tools(tools: Vec<Tool>) -> Vec<Tool> {
    if offered() {
        tools
    } else {
        without_tools(tools)
    }
}

fn without(text: &str) -> String {
    ADVICE.iter().fold(text.to_owned(), |text, (watch, wait)| {
        text.replace(watch, wait)
    })
}

fn without_tools(tools: Vec<Tool>) -> Vec<Tool> {
    tools
        .into_iter()
        .filter(|tool| tool.name != WATCH_JOB && tool.name != START_TRANSFER)
        .map(|mut tool| {
            tool.description = tool.description.map(|text| without(&text).into());
            tool
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    /// Every text that advises the tool, so a new one cannot be missed: a replacement that no
    /// longer matches leaves the name in place.
    #[tokio::test]
    async fn an_acp_chat_is_neither_offered_nor_told_of_a_job_watch_or_a_transfer() {
        let directory = tempfile::tempdir().unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(crate::session::SessionManager::new(
                directory.path().to_path_buf(),
            )),
        })
        .unwrap();
        let listed = client
            .list_tools(None, CancellationToken::new())
            .await
            .unwrap()
            .tools;
        for name in [WATCH_JOB, START_TRANSFER] {
            assert!(
                listed.iter().any(|tool| tool.name == name),
                "premise: {name} is offered everywhere else"
            );
        }
        let count = listed.len();
        let shown = without_tools(listed);
        assert_eq!(shown.len(), count - 2);
        for tool in &shown {
            let wire = serde_json::to_string(tool).unwrap();
            for name in [WATCH_JOB, START_TRANSFER] {
                assert!(!wire.contains(name), "{}: {wire}", tool.name);
            }
        }

        let minute = std::time::Duration::from_secs(60);
        for text in [
            client.get_info().unwrap().instructions.clone().unwrap(),
            sleep_too_long(),
            crate::tool_monitor::poll_pacing::held_note(minute, minute),
        ] {
            assert!(text.contains(WATCH_JOB), "premise: {text}");
            assert!(!without(&text).contains(WATCH_JOB), "{}", without(&text));
        }
    }
}
