//! Who wrote the files of an application from before public conversations had their own.

use anyhow::Result;
use biorouter_mcp::agent_drafter::store::Manifest;
use futures::future::BoxFuture;
use rmcp::model::CallToolRequestParams;

use super::next_turn::is_a_chat_of;
use crate::conversation::message::MessageContent;
use crate::session::{Session, SessionManager, SessionType};

/// Whether a private chat of the application, or the private chat that built it, holds a call that
/// can have written one of its files ([`biorouter_mcp::agent_drafter::folders`]).
pub(crate) fn may_be_private(app: Manifest) -> BoxFuture<'static, Result<bool>> {
    Box::pin(async move {
        let sessions = SessionManager::instance();
        let kinds = [SessionType::User, SessionType::Terminal];
        for row in sessions
            .list_sessions_by_types_including_empty(&kinds)
            .await?
        {
            let built_it = app.session_id.as_deref() == Some(row.id.as_str());
            if !row.privacy_tier.is_private() || !(built_it || is_a_chat_of(&row, &app)) {
                continue;
            }
            let chat = sessions.get_session(&row.id, true).await?;
            if calls_of(&chat).any(|call| can_write_a_file(call, built_it)) {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

fn calls_of(chat: &Session) -> impl Iterator<Item = &CallToolRequestParams> {
    chat.conversation
        .iter()
        .flat_map(|conversation| conversation.messages())
        .flat_map(|message| &message.content)
        .filter_map(|content| match content {
            MessageContent::ToolRequest(request) => request.tool_call.as_ref().ok(),
            _ => None,
        })
}

/// A chat of the application writes through its tools, also from inside a script. The chat that
/// built it names the folder.
fn can_write_a_file(call: &CallToolRequestParams, built_it: bool) -> bool {
    let arguments = serde_json::to_string(&call.arguments).unwrap_or_default();
    if built_it {
        return !call.name.ends_with("read_app") && arguments.contains("workspace/");
    }
    ["files_write", "compute_run", "compute_python"]
        .iter()
        .any(|tool| call.name.ends_with(tool) || arguments.contains(tool))
}
