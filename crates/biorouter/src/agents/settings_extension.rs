//! The `settings` capability: changing Biorouter's own settings from a chat, with
//! `settings__read` and `settings__change` (agent-settings design, "What the model sees").
//!
//! Registered in `PLATFORM_EXTENSIONS` before its host exists, so the wiring every capability
//! needs (the delegation-gate exclusion, the coding-agent bridge policy, the Code Execution
//! predicate, the `/agent/call_tool` refusal and the refusal at every door that attaches
//! extensions) lands once, beside Model setup's (agent-settings pull request W). Until the host
//! arrives with agent-settings S5 this client lists no tools and carries no instructions, and
//! the capability is not offered: it is off by default and kept out of the configuration
//! (`extension::NOT_YET_OFFERED`).

use crate::agents::{
    extension::PlatformExtensionContext,
    mcp_client::{Error, McpClientTrait, McpMeta},
};
use rmcp::model::{
    CallToolResult, Content, Implementation, InitializeResult, JsonObject, ListToolsResult,
    ProtocolVersion, ServerCapabilities,
};
use tokio_util::sync::CancellationToken;

/// The `PLATFORM_EXTENSIONS` key, and the prefix its tools carry.
pub const EXTENSION_NAME: &str = "settings";
/// The name a person reads for it.
pub const LABEL: &str = "Settings";
/// The read tool, as the model calls it.
pub const READ_TOOL: &str = "settings__read";
/// The change tool, as the model calls it. A sensitive change waits for the person's card.
pub const CHANGE_TOOL: &str = "settings__change";

/// What a call reaching this client answers while it has no host.
pub(crate) const NO_HOST: &str =
    "Settings can't be changed from a chat in this version. Use Settings instead.";

pub struct SettingsClient {
    info: InitializeResult,
}

impl SettingsClient {
    pub fn new(_context: PlatformExtensionContext) -> Self {
        Self {
            info: InitializeResult {
                protocol_version: ProtocolVersion::V_2025_03_26,
                capabilities: ServerCapabilities::default(),
                server_info: Implementation {
                    name: EXTENSION_NAME.into(),
                    title: Some(LABEL.into()),
                    version: "1.0.0".into(),
                    icons: None,
                    website_url: None,
                },
                instructions: None,
            },
        }
    }
}

#[async_trait::async_trait]
impl McpClientTrait for SettingsClient {
    async fn list_tools(
        &self,
        _next_cursor: Option<String>,
        _cancellation_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        Ok(ListToolsResult {
            tools: Vec::new(),
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        _name: &str,
        _arguments: Option<JsonObject>,
        _meta: McpMeta,
        _cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        Ok(CallToolResult::error(vec![Content::text(NO_HOST)]))
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> SettingsClient {
        let dir = tempfile::tempdir().unwrap();
        SettingsClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: std::sync::Arc::new(crate::session::SessionManager::new(
                dir.path().to_path_buf(),
            )),
        })
    }

    /// Until its host lands the capability offers nothing: no tool, no instructions, and a
    /// call that reaches it anyway changes nothing and says where settings are changed.
    #[tokio::test]
    async fn it_offers_nothing_until_a_host_is_installed() {
        let client = client();
        let tools = client
            .list_tools(None, CancellationToken::new())
            .await
            .unwrap();
        assert!(tools.tools.is_empty());
        let info = client.get_info().unwrap();
        assert!(info.instructions.is_none());
        assert_eq!(info.server_info.title.as_deref(), Some(LABEL));

        let answer = client
            .call_tool(
                "read",
                None,
                McpMeta::new(
                    "a-chat",
                    crate::privacy::CallCapability::for_test(
                        crate::privacy::ProviderTier::Private,
                        true,
                    ),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(answer.is_error, Some(true));
        assert_eq!(
            answer.content[0].as_text().map(|text| text.text.as_str()),
            Some(NO_HOST)
        );
    }
}
