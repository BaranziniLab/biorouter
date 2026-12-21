mod prompt;
mod schema;

use std::sync::Arc;

use rmcp::model::{CallToolRequestParams, ErrorData, Tool};
use serde_json::Value;

use super::reply_parts::{OfferedToolName, offered_tool_for_name};
use crate::conversation::message::{Message, MessageContent, ToolRequest};

const CAPTURE_ALIAS: &str = "workspace__workspace_capture_panel";
const READ_PANEL: &str = "workspace__workspace_read_panel";

struct Family {
    name: &'static str,
    actions: &'static [(&'static str, &'static str)],
}

const FAMILIES: &[Family] = &[
    Family {
        name: "todo__todo",
        actions: &[
            ("write", "todo__todo_write"),
            ("add", "todo__todo_add"),
            ("update", "todo__todo_update"),
            ("expand", "todo__todo_expand"),
        ],
    },
    Family {
        name: "memory__manage",
        actions: &[
            ("remember_memory", "memory__remember_memory"),
            ("remove_memory_category", "memory__remove_memory_category"),
            ("remove_specific_memory", "memory__remove_specific_memory"),
        ],
    },
    Family {
        name: "decisions__decision",
        actions: &[
            ("decide", "decisions__decide"),
            ("models", "decisions__decision_models"),
        ],
    },
    Family {
        name: "code_execution__modules",
        actions: &[
            ("read", "code_execution__read_module"),
            ("search", "code_execution__search_modules"),
        ],
    },
    Family {
        name: "code_execution__job",
        actions: &[
            ("start_transfer", "code_execution__start_transfer"),
            ("transfer_status", "code_execution__transfer_status"),
            ("cancel_transfer", "code_execution__cancel_transfer"),
            ("tool_job", "code_execution__tool_job"),
        ],
    },
    Family {
        name: "workspace__workspace",
        actions: &[
            ("list", "workspace__workspace_list"),
            (
                "read_conversation",
                "workspace__workspace_read_conversation",
            ),
            ("send_prompt", "workspace__workspace_send_prompt"),
            ("set_tools", "workspace__workspace_set_tools"),
            ("close", "workspace__workspace_close"),
            ("watch", "workspace__workspace_watch"),
            ("open", "workspace__workspace_open"),
            ("read_panel", READ_PANEL),
            ("show_in_panel", "workspace__workspace_show_in_panel"),
            ("orchestrate", "workspace__workspace_orchestrate"),
            ("monitor", "workspace__workspace_monitor"),
        ],
    },
];

struct FamilyRoute {
    name: &'static str,
    actions: Vec<(&'static str, Tool)>,
}

pub(crate) struct FamilyProjection {
    tools: Vec<Tool>,
    leaves: Vec<Tool>,
    routes: Vec<FamilyRoute>,
    allow_capture_alias: bool,
    enabled: bool,
}

impl FamilyProjection {
    pub(crate) fn new(leaves: &[Tool], eligible: impl Fn(&str) -> bool, enabled: bool) -> Self {
        let mut projection = Self {
            tools: Vec::with_capacity(leaves.len()),
            leaves: leaves.to_vec(),
            routes: Vec::new(),
            allow_capture_alias: enabled
                && leaves.iter().filter(|tool| tool.name == READ_PANEL).count() == 1
                && eligible(READ_PANEL),
            enabled,
        };
        let mut family_tools = Vec::new();
        if enabled {
            for family in FAMILIES {
                if leaves.iter().any(|tool| tool.name == family.name) {
                    continue;
                }
                let actions: Vec<_> = family
                    .actions
                    .iter()
                    .filter_map(|&(action, name)| {
                        let mut matching = leaves.iter().filter(|tool| tool.name == name);
                        let tool = matching.next()?;
                        (matching.next().is_none() && eligible(name)).then_some((action, tool))
                    })
                    .collect();
                if actions.is_empty() {
                    continue;
                }
                let Some(Value::Object(input_schema)) = schema::build_schema(&actions) else {
                    continue;
                };
                let description = actions
                    .iter()
                    .map(|(action, tool)| match &tool.description {
                        Some(description) => format!("{action}: {description}"),
                        None => (*action).to_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                family_tools.push(Tool::new(family.name, description, Arc::new(input_schema)));
                projection.routes.push(FamilyRoute {
                    name: family.name,
                    actions: actions
                        .into_iter()
                        .map(|(action, tool)| (action, tool.clone()))
                        .collect(),
                });
            }
        }

        for tool in leaves {
            let wire_name = projection.wire_name(tool.name.as_ref());
            if wire_name == tool.name {
                projection.tools.push(tool.clone());
            } else if let Some(index) = family_tools
                .iter()
                .position(|family| family.name == wire_name)
            {
                projection.tools.push(family_tools.remove(index));
            }
        }
        // The authoritative leaf slice is sorted by full name. Restore that ordering
        // after replacing leaves with names that may sort on either side of them.
        if !projection.routes.is_empty() {
            projection
                .tools
                .sort_by(|left, right| left.name.cmp(&right.name));
        }
        projection
    }

    pub(crate) fn tools(&self) -> &[Tool] {
        &self.tools
    }

    pub(crate) fn wire_name<'a>(&self, leaf: &'a str) -> &'a str {
        self.routes
            .iter()
            .find(|route| route.actions.iter().any(|(_, tool)| tool.name == leaf))
            .map_or(leaf, |route| route.name)
    }

    pub(crate) fn resolve_message(&self, message: &mut Message) {
        if !self.enabled {
            return;
        }
        for content in &mut message.content {
            if let MessageContent::ToolRequest(request) = content {
                self.resolve_request(request);
            }
        }
    }

    fn resolve_request(&self, request: &mut ToolRequest) {
        if let Ok(call) = &mut request.tool_call {
            if let Err(reason) = self.resolve_call(call) {
                request.tool_call = Err(ErrorData::invalid_params(reason, None));
            }
        }
    }

    fn resolve_call(&self, call: &mut CallToolRequestParams) -> Result<(), String> {
        let name = call.name.as_ref();
        if let Some(route) = self.routes.iter().find(|route| route.name == name) {
            let mut arguments = call.arguments.take().unwrap_or_default();
            let selector = arguments.remove("action");
            let Some((action, tool)) = route
                .actions
                .iter()
                .find(|(action, _)| selector.as_ref().and_then(Value::as_str) == Some(*action))
            else {
                return Err(format!("Choose an offered action for `{name}`."));
            };
            call.arguments = Some(schema::decode_arguments(action, tool, arguments)?);
            call.name = tool.name.clone();
            return Ok(());
        }

        match offered_tool_for_name(&self.leaves, name) {
            OfferedToolName::Offered(tool) => {
                if let Some((action, _)) = self
                    .routes
                    .iter()
                    .flat_map(|route| &route.actions)
                    .find(|(_, leaf)| leaf.name == tool.name)
                {
                    let native_action = tool
                        .input_schema
                        .get("properties")
                        .and_then(|properties| properties.get("action"))
                        .is_some();
                    if !native_action {
                        reject_conflicting_alias_action(call, action)?;
                    }
                }
            }
            OfferedToolName::Unresolved | OfferedToolName::Refused(_) => {
                if name == CAPTURE_ALIAS
                    || (name == "workspace_capture_panel"
                        && !self
                            .leaves
                            .iter()
                            .any(|tool| tool.name.ends_with("__workspace_capture_panel")))
                {
                    if !self.allow_capture_alias {
                        return Err("No panel capture tool is offered for this turn.".into());
                    }
                    reject_conflicting_alias_action(call, "read_panel")?;
                    call.name = CAPTURE_ALIAS.into();
                } else if FAMILIES.iter().any(|family| {
                    family.name == name || family.actions.iter().any(|(_, leaf)| *leaf == name)
                }) {
                    return Err(format!("No tool named `{name}` is offered for this turn."));
                }
            }
        }
        Ok(())
    }
}

fn reject_conflicting_alias_action(
    call: &mut CallToolRequestParams,
    expected: &str,
) -> Result<(), String> {
    if let Some(action) = call
        .arguments
        .as_mut()
        .and_then(|arguments| arguments.remove("action"))
    {
        if action.as_str() != Some(expected) {
            return Err(format!("The action conflicts with tool `{}`.", call.name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::CallToolRequestParams;
    use serde_json::json;

    fn leaf(name: &'static str, properties: Value) -> Tool {
        Tool::new(
            name,
            "fixture",
            json!({"type": "object", "properties": properties})
                .as_object()
                .unwrap()
                .clone(),
        )
    }

    fn request(name: &'static str, arguments: Value) -> ToolRequest {
        ToolRequest {
            id: "provider-id".into(),
            tool_call: Ok(CallToolRequestParams {
                name: name.into(),
                arguments: arguments.as_object().cloned(),
                task: None,
                meta: None,
            }),
            metadata: Some(serde_json::Map::from_iter([(
                "signature".into(),
                json!("signed"),
            )])),
            tool_meta: None,
        }
    }

    #[test]
    fn singleton_uses_only_the_offered_action_and_restores_its_native_selector() {
        let leaves = [leaf(
            "code_execution__tool_job",
            json!({"action": {"type": "string"}}),
        )];
        let projection = FamilyProjection::new(&leaves, |_| true, true);
        assert_eq!(projection.tools()[0].name, "code_execution__job");
        let mut offered = request(
            "code_execution__job",
            json!({"action": "tool_job", "operation": "status"}),
        );
        let metadata = offered.metadata.clone();
        projection.resolve_request(&mut offered);
        assert_eq!(offered.id, "provider-id");
        assert_eq!(offered.metadata, metadata);
        let call = offered.tool_call.unwrap();
        assert_eq!(call.name, "code_execution__tool_job");
        assert_eq!(call.arguments.unwrap()["action"], "status");

        for args in [
            json!({"action": "start_transfer"}),
            json!({"operation": "status"}),
            json!({"action": false}),
        ] {
            let mut withheld = request("code_execution__job", args);
            projection.resolve_request(&mut withheld);
            assert!(withheld.tool_call.is_err());
        }
    }

    #[test]
    fn replacements_collisions_and_bridge_keep_the_leaf_tools() {
        let leaves = [leaf("todo__todo_add", json!({}))];
        assert_eq!(
            FamilyProjection::new(&leaves, |_| false, true).tools(),
            leaves
        );
        assert_eq!(
            FamilyProjection::new(&leaves, |_| true, false).tools(),
            leaves
        );
        let collision = [leaves[0].clone(), leaf("todo__todo", json!({}))];
        assert_eq!(
            FamilyProjection::new(&collision, |_| true, true).tools(),
            collision
        );
    }

    #[test]
    fn retired_capture_alias_requires_an_offered_trusted_panel_read() {
        let panel = leaf(READ_PANEL, json!({}));
        let leaves = [panel];
        for projection in [
            FamilyProjection::new(&[], |_| true, true),
            FamilyProjection::new(&leaves, |_| false, true),
        ] {
            let mut capture = request(CAPTURE_ALIAS, json!({}));
            projection.resolve_request(&mut capture);
            assert!(capture.tool_call.is_err());
        }

        let projection = FamilyProjection::new(&leaves, |_| true, true);
        let mut capture = request("workspace_capture_panel", json!({}));
        projection.resolve_request(&mut capture);
        assert_eq!(capture.tool_call.unwrap().name, CAPTURE_ALIAS);

        let mut facade = request("workspace__workspace", json!({"action": "capture_panel"}));
        projection.resolve_request(&mut facade);
        assert!(facade.tool_call.is_err());
    }

    #[test]
    fn legacy_alias_never_changes_which_leaf_runs() {
        let leaves = [
            leaf("todo__todo_add", json!({})),
            leaf("todo__todo_write", json!({"items": {"type": "array"}})),
            leaf("other__todo_add", json!({})),
        ];
        let projection = FamilyProjection::new(&leaves, |_| true, true);
        let mut contradictory = request("todo__todo_add", json!({"action": "write"}));
        projection.resolve_request(&mut contradictory);
        assert!(contradictory.tool_call.is_err());
        let mut legacy = request("todo_write", json!({"action": "write", "items": []}));
        projection.resolve_request(&mut legacy);
        let call = legacy.tool_call.unwrap();
        assert_eq!(call.name, "todo_write");
        assert!(!call.arguments.unwrap().contains_key("action"));
        let mut ambiguous = request("todo_add", json!({"action": "write"}));
        let original = ambiguous.clone();
        projection.resolve_request(&mut ambiguous);
        assert_eq!(ambiguous, original);
    }
}
