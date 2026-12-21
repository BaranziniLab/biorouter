use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::code_execution_extension;
use super::extension_manager::ExtensionManager;
use super::reply_parts::survives_code_execution_filter;
use super::subagent_presets::ToolClamp;
use crate::config::ModeHandle;
use crate::hooks::HooksManager;
use crate::permission::tool_risk::ToolRiskRegistry;
use crate::privacy::CallCapability;
use crate::providers::coding_agent::bridge::{self, BridgeGrant, BridgeLease, BridgeToolDispatch};
use crate::session::session_manager::Session;
use crate::tool_inspection::ToolInspectionManager;

#[derive(Clone)]
pub(super) enum DoorFamily {
    Bundled(String),
    Installed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Withheld,
    Offered,
    ChatRecallOnly,
}

const VERDICTS: &[(&str, Verdict)] = &[
    ("a2ui", Verdict::Withheld),
    ("agent_drafter", Verdict::Withheld),
    ("browser", Verdict::Withheld),
    ("chatrecall", Verdict::ChatRecallOnly),
    ("code_execution", Verdict::Withheld),
    ("computercontroller", Verdict::Withheld),
    ("crew", Verdict::Withheld),
    ("decisions", Verdict::Withheld),
    ("developer", Verdict::Withheld),
    ("dictionary", Verdict::Withheld),
    ("extensionmanager", Verdict::Withheld),
    ("knowledge", Verdict::Offered),
    ("memory", Verdict::Withheld),
    ("models", Verdict::Withheld),
    ("settings", Verdict::Withheld),
    ("skills", Verdict::Withheld),
    ("todo", Verdict::Withheld),
    ("webdocuments", Verdict::Offered),
    ("workspace", Verdict::Withheld),
];

fn eligible(
    name: &str,
    family: Option<DoorFamily>,
    frontend_tool_names: &HashSet<String>,
    clamp: Option<&ToolClamp>,
) -> bool {
    if name.starts_with("platform__")
        || survives_code_execution_filter(name, "code_execution__", frontend_tool_names)
        || clamp.is_some_and(|clamp| !clamp.offers(name))
    {
        return false;
    }
    match family {
        Some(DoorFamily::Installed) => true,
        Some(DoorFamily::Bundled(family)) => match VERDICTS
            .iter()
            .find_map(|(key, verdict)| (*key == family).then_some(*verdict))
        {
            Some(Verdict::Offered) => true,
            Some(Verdict::ChatRecallOnly) => name == "chatrecall__chatrecall",
            Some(Verdict::Withheld) | None => false,
        },
        None => false,
    }
}

pub(super) async fn roster(
    manager: &ExtensionManager,
    session_id: &str,
    cap: CallCapability,
    frontend_tool_names: &HashSet<String>,
    clamp: Option<&ToolClamp>,
) -> Vec<(Tool, Uuid)> {
    manager
        .tool_door_catalogue(code_execution_extension::EXTENSION_NAME, cap, session_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(tool, family, registration)| {
            eligible(&tool.name, Some(family), frontend_tool_names, clamp)
                .then_some((tool, registration))
        })
        .collect()
}

tokio::task_local! {
    pub(super) static DOOR_REGISTRATION: (String, Uuid);
}

struct DoorDispatcher {
    manager: Arc<ExtensionManager>,
    owners: HashMap<String, Uuid>,
    clamp: Option<ToolClamp>,
}

#[async_trait::async_trait]
impl BridgeToolDispatch for DoorDispatcher {
    async fn preflight(
        &self,
        _session_id: &str,
        call: &CallToolRequestParams,
    ) -> Result<(), String> {
        if let Some(refusal) = self
            .clamp
            .as_ref()
            .and_then(|clamp| clamp.refusal(&call.name, call.arguments.as_ref()))
        {
            return Err(refusal);
        }
        Ok(())
    }

    async fn dispatch(
        &self,
        session_id: &str,
        call: CallToolRequestParams,
        capability: CallCapability,
        cancel: CancellationToken,
    ) -> Result<CallToolResult, String> {
        self.preflight(session_id, &call).await?;
        let registration = self.owners.get(call.name.as_ref()).copied().ok_or_else(|| {
            format!("`{}` isn't available to biorouter tool in this chat. Run biorouter tool list to see what is.", call.name)
        })?;
        DOOR_REGISTRATION
            .scope((call.name.to_string(), registration), async {
                let result = self
                    .manager
                    .dispatch_tool_call(session_id, call, capability, cancel)
                    .await
                    .map_err(bridge::bridged_dispatch_error_text)?;
                result
                    .result
                    .await
                    .map_err(|error| crate::providers::formats::tool_error_text(&error))
            })
            .await
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn build_grant(
    session: &Session,
    cap: CallCapability,
    mode: ModeHandle,
    cancel: &CancellationToken,
    manager: &Arc<ExtensionManager>,
    inspections: Arc<ToolInspectionManager>,
    frontend_tool_names: &HashSet<String>,
    clamp: Option<&ToolClamp>,
    hooks: Arc<HooksManager>,
    tool_risks: Arc<ToolRiskRegistry>,
) -> BridgeGrant {
    let entries = roster(manager, &session.id, cap, frontend_tool_names, clamp).await;
    let owners = entries
        .iter()
        .map(|(tool, registration)| (tool.name.to_string(), *registration))
        .collect();
    let tools = entries.into_iter().map(|(tool, _)| tool).collect();
    let dispatcher = DoorDispatcher {
        manager: Arc::clone(manager),
        owners,
        clamp: clamp.cloned(),
    };
    BridgeGrant::door(
        session.clone(),
        mode,
        Arc::new(dispatcher),
        inspections,
        cap,
        tools,
        cancel.child_token(),
        hooks,
        tool_risks,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn issue_for_shell(
    session: &Session,
    cap: CallCapability,
    mode: ModeHandle,
    cancel: &CancellationToken,
    manager: &Arc<ExtensionManager>,
    inspections: Arc<ToolInspectionManager>,
    frontend_tool_names: &HashSet<String>,
    clamp: Option<&ToolClamp>,
    hooks: Arc<HooksManager>,
    tool_risks: Arc<ToolRiskRegistry>,
) -> Option<BridgeLease> {
    bridge::base_url()?;
    let grant = build_grant(
        session,
        cap,
        mode,
        cancel,
        manager,
        inspections,
        frontend_tool_names,
        clamp,
        hooks,
        tool_risks,
    )
    .await;
    bridge::issue(grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_tool_has_a_door_verdict() {
        let mcp: HashSet<_> = biorouter_mcp::BUILTIN_EXTENSIONS.keys().copied().collect();
        let platform: HashSet<_> = super::super::extension::PLATFORM_EXTENSIONS
            .keys()
            .copied()
            .collect();
        assert_eq!(mcp.len(), 7);
        assert_eq!(platform.len(), 12);
        assert!(mcp.is_disjoint(&platform));
        let verdicts: HashSet<_> = VERDICTS.iter().map(|(key, _)| *key).collect();
        assert_eq!(verdicts.len(), VERDICTS.len());
        assert_eq!(verdicts, mcp.union(&platform).copied().collect());
        let offered: HashSet<_> = VERDICTS
            .iter()
            .filter_map(|(key, verdict)| (*verdict != Verdict::Withheld).then_some(*key))
            .collect();
        assert_eq!(
            offered,
            HashSet::from(["knowledge", "webdocuments", "chatrecall"])
        );
    }

    #[test]
    fn the_door_withholds_everything_the_chat_keeps_direct() {
        let frontend = HashSet::from(["custom__render".into()]);
        for name in [
            "custom__render",
            "platform__future_tool",
            "workflow__final_output",
            "workspace__subagent",
            "subagent",
            "developer__shell",
            "developer__text_editor",
            "knowledge__kb_delete_base",
        ] {
            assert!(
                !eligible(name, Some(DoorFamily::Installed), &frontend, None),
                "{name}"
            );
        }
        assert!(eligible(
            "custom__read",
            Some(DoorFamily::Installed),
            &frontend,
            None
        ));
    }

    #[test]
    fn door_uses_registered_identity_and_denies_unclassified_builtins() {
        let frontend = HashSet::new();
        for (family, name, offered) in [
            ("a2ui", "a2ui__other_tool", false),
            ("developer", "developer__shell_status", false),
            ("agent_drafter", "agent_drafter__draft", false),
            ("extensionmanager", "extensionmanager__install", false),
            ("skills", "skills__search", false),
            ("future", "future__read", false),
            ("knowledge", "knowledge__search", true),
            ("webdocuments", "webdocuments__search", true),
            ("chatrecall", "chatrecall__chatrecall", true),
            ("chatrecall", "chatrecall__future", false),
        ] {
            assert_eq!(
                eligible(
                    name,
                    Some(DoorFamily::Bundled(family.into())),
                    &frontend,
                    None
                ),
                offered,
                "{name}"
            );
        }
        assert!(!eligible("knowledge__lookalike", None, &frontend, None));
        assert!(eligible(
            "autovisualizer__read",
            Some(DoorFamily::Installed),
            &frontend,
            None
        ));
    }
}
