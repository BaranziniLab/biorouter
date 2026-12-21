use super::FamilyProjection;
use crate::agents::extension::ExtensionInfo;

impl FamilyProjection {
    pub(in crate::agents) fn direct_call_label(&self, leaf_name: &str) -> Option<String> {
        self.routes.iter().find_map(|route| {
            route.actions.iter().find_map(|(action, leaf)| {
                (leaf.name == leaf_name).then(|| format!("`{}` (action: \"{action}\")", route.name))
            })
        })
    }

    pub(in crate::agents) fn project_prompt_entry(&self, info: &mut ExtensionInfo) {
        if !info.tool_roster_known || info.withheld_note.is_some() {
            return;
        }

        let label = |leaf: &str| -> Option<String> {
            let name = format!("{}__{leaf}", info.name);
            self.direct_call_label(&name)
                .or_else(|| {
                    info.directly_callable_tools
                        .iter()
                        .any(|tool| tool == leaf)
                        .then(|| format!("`{name}`"))
                })
                .or_else(|| {
                    info.available_tools
                        .iter()
                        .any(|tool| tool == leaf)
                        .then(|| format!("`{leaf}` from the script module"))
                })
        };

        let prefix = format!("{}__", info.name);
        let routes: Vec<_> = self
            .routes
            .iter()
            .filter_map(|route| {
                let family = route.name.strip_prefix(&prefix)?;
                Some((family, &route.actions))
            })
            .collect();
        if routes.is_empty() {
            return;
        }

        match info.name.as_str() {
            "workspace" => {
                info.instructions = workspace_guidance(&info.instructions, &label);
            }
            "todo" => {
                info.instructions = todo_guidance(&info.instructions, &label);
            }
            "decisions"
                if info
                    .instructions
                    .starts_with("Decision models answer typed questions") =>
            {
                let mut instructions = String::from(
                    "Decision models answer typed questions (yes or no, a choice, a score) about text with probabilities.",
                );
                if let Some(decide) = label("decide") {
                    instructions.push_str(&format!(" Use {decide} to screen many pieces at once, with every question for a chunk in one call."));
                }
                if let Some(models) = label("decision_models") {
                    instructions.push_str(&format!(" Use {models} to see which models this chat may use and how large a chunk each takes."));
                }
                info.instructions = instructions;
            }
            "code_execution" => {
                info.instructions = module_guidance(&info.instructions, &label);
            }
            "memory" => {
                info.instructions = memory_guidance(&info.instructions, &label);
            }
            _ => {}
        }

        for (family, actions) in routes {
            let project = |roster: &mut Vec<String>| {
                let previous_len = roster.len();
                roster.retain(|name| {
                    !actions
                        .iter()
                        .any(|(_, leaf)| leaf.name.strip_prefix(&prefix) == Some(name.as_str()))
                });
                if roster.len() < previous_len {
                    roster.push(family.to_string());
                    roster.sort();
                }
            };
            project(&mut info.available_tools);
            project(&mut info.directly_callable_tools);
        }
    }
}

fn workspace_guidance(instructions: &str, label: &impl Fn(&str) -> Option<String>) -> String {
    if !instructions.starts_with("Workspace Control\n") {
        return instructions.to_owned();
    }
    instructions.split("\n- ").enumerate().filter_map(|(index, block)| {
        if index == 0 {
            return Some(block.to_owned());
        }
        let (tool, body) = block.split_once(": ")?;
        let title = label(tool)?;
        let mut body = body.to_owned();
        if tool == "workspace_list" {
            body = body.replace(
                " To\n  learn what a chat is doing now, list it, then read its tool_calls.",
                " To learn what a chat is doing now, read its tool_calls when conversation reading is offered.",
            );
        }
        if tool == "workspace_watch" {
            body = body.replace("never poll workspace_read_conversation", "never poll for conversation progress");
        }
        if tool == "subagent" {
            body = body.replace(
                " For a staged run the user asked for, plan phases with\n  workspace_orchestrate.",
                &label("workspace_orchestrate").map_or_else(String::new, |orchestrate| {
                    format!(" For a staged run the user asked for, plan phases with {orchestrate}.")
                }),
            );
        }
        // The common footer follows the last bullet, even when that action is unavailable.
        let body = body.split_once("\nOnly the workspace tools").map_or(body.as_str(), |(body, _)| body);
        Some(format!("{title}: {body}"))
    }).collect::<Vec<_>>().join("\n- ")
        + "\nUse only the workspace tools offered. Use chatrecall to search past conversations by content, Memory for durable facts, and ingest_conversation to fold a conversation into a knowledge base. Re-read externalized payloads with read_session_blob. Use these capabilities only when offered."
}

fn todo_guidance(instructions: &str, label: &impl Fn(&str) -> Option<String>) -> String {
    if !instructions.starts_with("A checklist for multi-step work;") {
        return instructions.to_owned();
    }
    let fallback = label("todo_update").map_or_else(String::new, |update| {
        format!(
            "Where no tool offers that field, use {update} in the same\n  message as real work."
        )
    });
    let operations = [
        ("todo_expand", "splits a broad item in place"),
        ("todo_add", "inserts items with `after`"),
        (
            "todo_write",
            "seeds or replaces the whole list and renumbers IDs",
        ),
    ]
    .into_iter()
    .filter_map(|(tool, purpose)| label(tool).map(|call| format!("- {call} {purpose}.\n")))
    .collect::<String>();
    instructions.replace(
        "Where no tool offers that field, send `todo_update` in the same\n  message as real work.",
        &fallback,
    ).replace(
        "- A broad item that turns out to be several steps: `todo_expand`\n  it in place. `todo_add` (with `after`) inserts; `todo_write`\n  only seeds or replaces the whole list and renumbers ids.\n",
        &operations,
    )
}

fn module_guidance(instructions: &str, label: &impl Fn(&str) -> Option<String>) -> String {
    let Some((start, discovery)) = instructions.split_once("Discovery uses the top-level ") else {
        return instructions.to_owned();
    };
    let Some((_, waiting)) = discovery.split_once("Waiting on a long-running job:") else {
        return instructions.to_owned();
    };
    let mut guidance = String::from(start);
    if let Some(search) = label("search_modules") {
        guidance.push_str(&format!(
            "For an unknown tool, use {search} once for complete imports and signatures. "
        ));
    }
    if let Some(read) = label("read_module") {
        guidance.push_str(&format!(
            "Use {read} only when you know the module and still need a signature. "
        ));
    }
    guidance.push_str("Use discovery outside the script. Code Execution is not an importable module. Write one script with all needed imports and chain dependent results.\n\nWaiting on a long-running job:");
    guidance.push_str(waiting);
    guidance
}

fn memory_guidance(instructions: &str, label: &impl Fn(&str) -> Option<String>) -> String {
    let Some((start, tools)) = instructions.split_once("Effective tools:\n") else {
        return instructions.to_owned();
    };
    let Some((_, scope)) = tools.split_once("Scope and consent:") else {
        return instructions.to_owned();
    };
    let mut guidance = format!("{start}Effective tools:\n");
    for (tool, purpose) in [
        ("remember_memory", "adds one note"),
        ("retrieve_memories", "reads a category. The local-only wildcard `category=\"*\"` reads all project-local categories"),
        ("remove_specific_memory", "removes one exact entry. Retrieve its category first and pass the body back verbatim"),
        ("remove_memory_category", "removes one category. `category=\"*\"` clears that scope"),
    ] {
        if let Some(tool) = label(tool) {
            guidance.push_str(&format!("- {tool} {purpose}.\n"));
        }
    }
    guidance.push_str("\nScope and consent:");
    let (policy, saved_memories) = scope
        .split_once("**Here are the user's currently saved memories:**")
        .map_or((scope, None), |(policy, memories)| (policy, Some(memories)));
    guidance.push_str(&policy.replace(
        "`retrieve_memories(category=\"*\",\n  is_global=true)` is refused; read a relevant named global category only",
        "the local wildcard is refused in global scope. Read a relevant named global category only",
    ));
    if let Some(memories) = saved_memories {
        guidance.push_str("**Here are the user's currently saved memories:**");
        let (intro, notes) = memories
            .split_once("Do not bring up memories unless relevant.")
            .unwrap_or_default();
        if !intro.is_empty() {
            guidance.push_str(&intro.replace(
                "have to be fetched with retrieve_memories",
                "can be fetched with the category reader when offered",
            ));
            guidance.push_str("Do not bring up memories unless relevant.");
            guidance.push_str(notes);
        } else {
            guidance.push_str(memories);
        }
    }
    guidance
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::ExtensionClassification;
    use rmcp::model::Tool;
    use serde_json::json;

    fn tool(name: &'static str) -> Tool {
        Tool::new(
            name,
            "fixture",
            json!({"type": "object"}).as_object().unwrap().clone(),
        )
    }

    #[test]
    fn direct_families_do_not_rename_script_imports_or_advertise_hidden_workspace_actions() {
        let leaves = [tool("workspace__workspace_open")];
        let projection = FamilyProjection::new(&leaves, |_| true, true);
        let mut workspace = ExtensionInfo::classified(
            "workspace",
            "Workspace Control\n- workspace_open: focus a chat.\n- workspace_list: find chats.\n- workspace_read_panel: read a PNG.",
            false,
            ExtensionClassification::Capability,
        );
        workspace.tool_roster_known = true;
        workspace.available_tools = vec!["workspace_open".into(), "workspace_list".into()];
        workspace.directly_callable_tools = vec!["workspace_open".into()];

        projection.project_prompt_entry(&mut workspace);

        assert_eq!(workspace.directly_callable_tools, ["workspace"]);
        assert_eq!(workspace.available_tools, ["workspace", "workspace_list"]);
        assert!(workspace.instructions.contains("action: \"open\""));
        assert!(workspace
            .instructions
            .contains("`workspace_list` from the script module: find chats"));
        assert!(!workspace.instructions.contains("workspace_read_panel"));
        assert!(projection
            .direct_call_label("workspace__workspace_read_panel")
            .is_none());
    }

    #[test]
    fn the_bridge_preserves_its_leaf_roster_and_checklist_label() {
        let leaves = [tool("todo__todo_write")];
        let projection = FamilyProjection::new(&leaves, |_| true, false);
        let mut todo = ExtensionInfo::classified(
            "todo",
            "Use `todo_write` to seed the list.",
            false,
            ExtensionClassification::Capability,
        );
        todo.tool_roster_known = true;
        todo.available_tools = vec!["todo_write".into()];
        todo.directly_callable_tools = vec!["todo_write".into()];

        projection.project_prompt_entry(&mut todo);

        assert_eq!(todo.directly_callable_tools, ["todo_write"]);
        assert!(todo.instructions.contains("`todo_write`"));
        assert!(projection.direct_call_label("todo__todo_write").is_none());
    }

    #[test]
    fn the_builtin_templates_describe_only_the_current_direct_actions() {
        use crate::agents::prompt_manager::PromptManager;

        let leaves = [tool("todo__todo_write"), tool("workspace__workspace_watch")];
        let projection = FamilyProjection::new(&leaves, |_| true, true);
        let mut workspace =
            ExtensionInfo::classified("workspace", "", false, ExtensionClassification::Capability);
        workspace.tool_roster_known = true;
        workspace.available_tools = vec!["workspace_watch".into()];
        workspace.directly_callable_tools = vec!["workspace_watch".into()];
        let prompt = PromptManager::new()
            .builder()
            .with_extension(workspace)
            .with_checklist_enforcement(true)
            .with_tool_families(&projection)
            .build();

        assert!(prompt.contains("your first action is `todo__todo` (action: \"write\")"));
        assert!(prompt.contains("Use `workspace__workspace` (action: \"watch\") to wait"));
        assert!(!prompt.contains("`todo__todo_write`"));
        assert!(!prompt.contains("`workspace_watch`"));
    }
}
