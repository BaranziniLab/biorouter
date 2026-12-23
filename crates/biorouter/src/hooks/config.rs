//! Hook configuration: schema, loading from global config + project file,
//! and merge semantics (project hooks extend global hooks).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Deserializer};
use tracing::warn;

use super::event::HookEvent;
use super::matcher::{self, InputMatcher};
use crate::config::{Config, ConfigError};
use crate::logging::yaml_error;

/// File name of the project-level hooks file, relative to the session
/// working directory.
pub const PROJECT_HOOKS_FILE: &str = ".biorouter/hooks.yaml";

/// A single hook handler definition.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookDefinition {
    /// Run a shell command. The event payload JSON is piped to stdin.
    Command {
        command: String,
        /// Timeout in seconds (default 60).
        #[serde(default)]
        timeout: Option<u64>,
    },
    /// Ask an LLM judge whether the event is OK. The judge receives the
    /// payload JSON and must answer {"ok": bool, "reason": string}.
    Prompt {
        prompt: String,
        /// Optional model override (e.g. a fast/cheap model).
        #[serde(default)]
        model: Option<String>,
        /// Optional provider override; requires `model` to be set too.
        #[serde(default)]
        provider: Option<String>,
        /// Timeout in seconds (default 30).
        #[serde(default)]
        timeout: Option<u64>,
    },
}

/// A matcher plus the hooks to run when it matches.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct HookMatcherGroup {
    /// `None`, `""` or `"*"` match everything. Otherwise exact match, with
    /// regex (incl. `a|b` alternation) as fallback.
    #[serde(default)]
    pub matcher: Option<String>,
    /// Optional narrowing filter on the event's `tool_input` (BR-27): either a
    /// regex searched against the whole input JSON, or a map of dotted field
    /// path -> regex (all must match). Groups that declare one never match an
    /// event without a `tool_input`.
    #[serde(default)]
    pub input_matcher: Option<InputMatcher>,
    pub hooks: Vec<HookDefinition>,
}

impl HookMatcherGroup {
    /// Whether this group applies to an event with this matcher key (the tool
    /// name / source / trigger, `None` for match-all events) and tool input.
    pub fn matches(
        &self,
        matcher_key: Option<&str>,
        tool_input: Option<&serde_json::Value>,
    ) -> bool {
        let name_matches = match matcher_key {
            Some(key) => matcher::matcher_matches(self.matcher.as_deref(), key),
            None => true,
        };
        name_matches
            && self
                .input_matcher
                .as_ref()
                .is_none_or(|input_matcher| input_matcher.matches(tool_input))
    }

    /// [`Self::matches`] with the key under every id of a renamed extension,
    /// even while both ids are configured
    /// ([`matcher::matcher_matches_any_id`]): the groups that may still
    /// restrict a call.
    pub fn matches_any_id(
        &self,
        matcher_key: Option<&str>,
        tool_input: Option<&serde_json::Value>,
    ) -> bool {
        let name_matches = match matcher_key {
            Some(key) => matcher::matcher_matches_any_id(self.matcher.as_deref(), key),
            None => true,
        };
        name_matches
            && self
                .input_matcher
                .as_ref()
                .is_none_or(|input_matcher| input_matcher.matches(tool_input))
    }
}

/// Parsed hooks configuration: event name -> matcher groups.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HooksConfig {
    pub events: HashMap<HookEvent, Vec<HookMatcherGroup>>,
    /// Only meaningful in the global config: opt-in for running
    /// project-level `.biorouter/hooks.yaml` hooks.
    pub allow_project_hooks: bool,
}

impl HooksConfig {
    pub fn is_empty(&self) -> bool {
        self.events.values().all(|groups| groups.is_empty())
    }

    /// Append another config's hook groups after this one's (extend, never
    /// replace), per event.
    pub fn extend_with(&mut self, other: HooksConfig) {
        for (event, groups) in other.events {
            self.events.entry(event).or_default().extend(groups);
        }
    }
}

/// An event name that is not one of Biorouter's, for a log. Only what looks like a name is quoted: a
/// key of the wrong mapping can be anything.
fn unknown_event(name: &str) -> String {
    if name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphabetic()) {
        format!("unknown event '{name}'")
    } else {
        "an event whose name is not one word".to_owned()
    }
}

/// Which part of an event's value is not what it should be, and what belongs there. A log gets this
/// in place of the parser's error, which quotes what it found: a hook's command can hold a key.
fn malformed_part(value: &serde_json::Value) -> String {
    let Some(groups) = value.as_array() else {
        return "its value is not a list of groups".to_owned();
    };
    let malformed = groups
        .iter()
        .zip(1..)
        .find(|(group, _)| HookMatcherGroup::deserialize(*group).is_err());
    let Some((group, number)) = malformed else {
        return "a group is not of the right form".to_owned();
    };
    if !group.is_object() {
        return format!("group {number} is not a mapping with `hooks`");
    }
    let Some(hooks) = group.get("hooks") else {
        return format!("group {number} has no `hooks`");
    };
    let Some(hooks) = hooks.as_array() else {
        return format!("`hooks` of group {number} is not a list");
    };
    match hooks
        .iter()
        .position(|hook| HookDefinition::deserialize(hook).is_err())
    {
        Some(index) => format!(
            "hook {} of group {number} is neither `type: command` with a `command` nor \
             `type: prompt` with a `prompt`, or its `timeout` is not a whole number of seconds",
            index + 1
        ),
        None => format!(
            "`matcher` of group {number} is not text, or its `input_matcher` is not text or a \
             mapping of fields to text"
        ),
    }
}

// Unknown event names and malformed groups are skipped with a warning rather
// than failing the whole config, so future event names stay forward-compatible.
impl<'de> Deserialize<'de> for HooksConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(deserializer)?;
        let mut config = HooksConfig::default();
        for (key, value) in raw {
            if key == "allow_project_hooks" {
                config.allow_project_hooks = value.as_bool().unwrap_or(false);
                continue;
            }
            let Some(event) = HookEvent::from_str_opt(&key) else {
                warn!("hooks config: {} ignored", unknown_event(&key));
                continue;
            };
            match Vec::<HookMatcherGroup>::deserialize(&value) {
                Ok(groups) => {
                    config.events.insert(event, groups);
                }
                Err(_) => warn!(
                    "hooks config: no hook of {event} from this file will run: {}",
                    malformed_part(&value)
                ),
            }
        }
        Ok(config)
    }
}

/// Load the `hooks:` section from the global Biorouter config
/// (`~/.config/biorouter/config.yaml`, env override `BIOROUTER_HOOKS`).
pub fn load_global_config() -> HooksConfig {
    match Config::global().get_param::<HooksConfig>("hooks") {
        Ok(config) => config,
        Err(ConfigError::NotFound(_)) => HooksConfig::default(),
        Err(e) => {
            warn!(
                "hooks: no hook of the global configuration will run: {}. `hooks` is a mapping of \
                 event names to lists of groups",
                e.for_log()
            );
            HooksConfig::default()
        }
    }
}

/// Project hooks file wrapper: `.biorouter/hooks.yaml` uses the same schema
/// as the global config, under a top-level `hooks:` key.
#[derive(Deserialize)]
struct ProjectHooksFile {
    hooks: HooksConfig,
}

/// Parse a project hooks file's contents. Accepts either a top-level
/// `hooks:` mapping or the bare event mapping.
pub fn parse_project_hooks(contents: &str) -> Option<HooksConfig> {
    if let Ok(file) = serde_yaml::from_str::<ProjectHooksFile>(contents) {
        return Some(file.hooks);
    }
    match serde_yaml::from_str::<HooksConfig>(contents) {
        Ok(config) if !config.is_empty() => Some(config),
        Ok(_) => None,
        Err(e) => {
            warn!(
                "hooks: no hook of {PROJECT_HOOKS_FILE} will run: {}. The file is a mapping of \
                 event names to lists of groups",
                yaml_error(&e)
            );
            None
        }
    }
}

/// A cached project hooks config keyed by file mtime.
#[derive(Debug, Clone)]
pub struct CachedProjectHooks {
    pub mtime: Option<SystemTime>,
    pub config: HooksConfig,
}

/// Read (or report absent) the project hooks file for a working directory.
pub fn read_project_hooks(working_dir: &Path) -> CachedProjectHooks {
    let path: PathBuf = working_dir.join(PROJECT_HOOKS_FILE);
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let config = match std::fs::read_to_string(&path) {
        Ok(contents) => parse_project_hooks(&contents).unwrap_or_default(),
        Err(_) => HooksConfig::default(),
    };
    CachedProjectHooks { mtime, config }
}

/// Current mtime of the project hooks file (None if absent).
pub fn project_hooks_mtime(working_dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(working_dir.join(PROJECT_HOOKS_FILE))
        .and_then(|m| m.modified())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
PreToolUse:
  - matcher: "developer__shell|developer__text_editor"
    hooks:
      - type: command
        command: "./guard.sh"
        timeout: 30
      - type: prompt
        prompt: "Block writes outside the project."
PreCompact:
  - matcher: "auto"
    hooks:
      - type: command
        command: "backup.sh"
"#;

    #[test]
    fn parses_events_matchers_and_hook_types() {
        let config: HooksConfig = serde_yaml::from_str(SAMPLE).unwrap();
        let pre_tool = &config.events[&HookEvent::PreToolUse];
        assert_eq!(pre_tool.len(), 1);
        assert_eq!(
            pre_tool[0].matcher.as_deref(),
            Some("developer__shell|developer__text_editor")
        );
        assert_eq!(pre_tool[0].hooks.len(), 2);
        assert!(matches!(
            &pre_tool[0].hooks[0],
            HookDefinition::Command { command, timeout: Some(30) } if command == "./guard.sh"
        ));
        assert!(matches!(
            &pre_tool[0].hooks[1],
            HookDefinition::Prompt {
                model: None,
                provider: None,
                ..
            }
        ));
        assert_eq!(config.events[&HookEvent::PreCompact].len(), 1);
        assert!(!config.allow_project_hooks);
    }

    #[test]
    fn unknown_event_is_skipped_not_fatal() {
        let yaml = r#"
FileChanged:
  - hooks: [{ type: command, command: "x" }]
Stop:
  - hooks: [{ type: command, command: "y" }]
"#;
        let config: HooksConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.events.len(), 1);
        assert!(config.events.contains_key(&HookEvent::Stop));
    }

    /// A parser's error quotes the text it found, and a hook's command can hold a key. The log says
    /// which event, which group and which hook, and what belongs there.
    #[test]
    fn a_malformed_hooks_entry_is_logged_by_its_place() {
        let captured = crate::test_tracing::Captured::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        tracing::subscriber::with_default(captured.subscriber(), || {
            for (entry, _) in MALFORMED {
                assert!(parse_project_hooks(entry).is_none(), "{entry}");
            }
            let global = HashMap::from([("HOOKS".to_owned(), "curl -H zebraword".to_owned())]);
            let loaded = runtime
                .block_on(crate::config::base::with_config_overrides(global, async {
                    load_global_config()
                }));
            assert!(loaded.is_empty());
        });

        let text = captured.text();
        for (entry, line) in MALFORMED {
            assert!(text.contains(line), "{entry}: no {line:?} in:\n{text}");
        }
        let line = "no hook of the global configuration will run: a value is not of the kind it";
        assert!(text.contains(line), "no {line:?} in:\n{text}");
        assert!(!text.contains("zebraword"), "{text}");
    }

    const MALFORMED: &[(&str, &str)] = &[
        (
            "Stop: curl -H zebraword",
            "no hook of Stop from this file will run: its value is not a list of groups",
        ),
        (
            "PreCompact: [curl -H zebraword]",
            "no hook of PreCompact from this file will run: group 1 is not a mapping with `hooks`",
        ),
        (
            "PreToolUse: [{hooks: [{type: command, command: ok}]}, {command: zebraword}]",
            "no hook of PreToolUse from this file will run: group 2 has no `hooks`",
        ),
        (
            "PostToolUse: [{hooks: curl -H zebraword}]",
            "no hook of PostToolUse from this file will run: `hooks` of group 1 is not a list",
        ),
        (
            "SessionStart: [{hooks: [{type: command, command: ok}, curl -H zebraword]}]",
            "no hook of SessionStart from this file will run: hook 2 of group 1 is neither",
        ),
        (
            "SessionEnd: [{hooks: [{type: command, command: ok, timeout: zebraword}]}]",
            "no hook of SessionEnd from this file will run: hook 1 of group 1 is neither",
        ),
        (
            "Notification: [{matcher: [zebraword], hooks: []}]",
            "no hook of Notification from this file will run: `matcher` of group 1 is not text",
        ),
        (
            "curl -H zebraword: []",
            "an event whose name is not one word ignored",
        ),
        (
            "- curl -H zebraword",
            "no hook of .biorouter/hooks.yaml will run: not the YAML it should be at line 1",
        ),
    ];

    #[test]
    fn malformed_group_is_skipped_not_fatal() {
        let yaml = r#"
Stop: "not a list"
PreToolUse:
  - hooks: [{ type: command, command: "ok" }]
"#;
        let config: HooksConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.events.len(), 1);
        assert!(config.events.contains_key(&HookEvent::PreToolUse));
    }

    #[test]
    fn allow_project_hooks_flag_parses() {
        let yaml = "allow_project_hooks: true\n";
        let config: HooksConfig = serde_yaml::from_str(yaml).unwrap();
        assert!(config.allow_project_hooks);
        assert!(config.is_empty());
    }

    #[test]
    fn merge_appends_project_groups_after_global() {
        let mut global: HooksConfig =
            serde_yaml::from_str("Stop:\n  - hooks: [{ type: command, command: \"global.sh\" }]\n")
                .unwrap();
        let project: HooksConfig = serde_yaml::from_str(
            "Stop:\n  - hooks: [{ type: command, command: \"project.sh\" }]\nPreCompact:\n  - hooks: [{ type: command, command: \"p.sh\" }]\n",
        )
        .unwrap();
        global.extend_with(project);
        let stop = &global.events[&HookEvent::Stop];
        assert_eq!(stop.len(), 2);
        assert!(
            matches!(&stop[0].hooks[0], HookDefinition::Command { command, .. } if command == "global.sh")
        );
        assert!(
            matches!(&stop[1].hooks[0], HookDefinition::Command { command, .. } if command == "project.sh")
        );
        assert!(global.events.contains_key(&HookEvent::PreCompact));
    }

    #[test]
    fn project_file_accepts_hooks_root_and_bare_mapping() {
        let with_root = "hooks:\n  Stop:\n    - hooks: [{ type: command, command: \"a\" }]\n";
        let bare = "Stop:\n  - hooks: [{ type: command, command: \"a\" }]\n";
        assert!(parse_project_hooks(with_root)
            .unwrap()
            .events
            .contains_key(&HookEvent::Stop));
        assert!(parse_project_hooks(bare)
            .unwrap()
            .events
            .contains_key(&HookEvent::Stop));
    }

    // ---- BR-27: tool_input matchers ----

    #[test]
    fn parses_input_matcher_in_both_forms() {
        let yaml = r#"
PreToolUse:
  - matcher: "developer__shell"
    input_matcher: "rm\\s+-rf"
    hooks: [{ type: command, command: "guard.sh" }]
  - matcher: "developer__text_editor"
    input_matcher:
      command: "^write$"
      path: "^/etc/"
    hooks: [{ type: command, command: "etc-guard.sh" }]
"#;
        let config: HooksConfig = serde_yaml::from_str(yaml).unwrap();
        let groups = &config.events[&HookEvent::PreToolUse];
        assert_eq!(
            groups[0].input_matcher,
            Some(InputMatcher::Any("rm\\s+-rf".to_string()))
        );
        assert!(matches!(
            &groups[1].input_matcher,
            Some(InputMatcher::Fields(fields)) if fields.len() == 2
        ));
    }

    #[test]
    fn group_without_input_matcher_is_unchanged() {
        let config: HooksConfig = serde_yaml::from_str(SAMPLE).unwrap();
        let group = &config.events[&HookEvent::PreToolUse][0];
        assert_eq!(group.input_matcher, None);
        assert!(group.matches(Some("developer__shell"), None));
        assert!(group.matches(Some("developer__shell"), Some(&serde_json::json!({}))));
        assert!(!group.matches(Some("memory__store"), None));
    }

    #[test]
    fn group_matches_requires_name_and_input() {
        let yaml = r#"
PreToolUse:
  - matcher: "developer__shell"
    input_matcher:
      command: "rm\\s+-rf"
    hooks: [{ type: command, command: "guard.sh" }]
"#;
        let config: HooksConfig = serde_yaml::from_str(yaml).unwrap();
        let group = &config.events[&HookEvent::PreToolUse][0];
        let dangerous = serde_json::json!({"command": "rm -rf /"});
        let benign = serde_json::json!({"command": "ls -la"});

        assert!(group.matches(Some("developer__shell"), Some(&dangerous)));
        // Right tool, harmless input.
        assert!(!group.matches(Some("developer__shell"), Some(&benign)));
        // Right input, wrong tool.
        assert!(!group.matches(Some("memory__store"), Some(&dangerous)));
        // Event with no tool input.
        assert!(!group.matches(Some("developer__shell"), None));
    }

    #[test]
    fn hooks_config_parses_from_json_env_style() {
        // get_param's env path goes through serde_json
        let json =
            r#"{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"x"}]}]}"#;
        let config: HooksConfig = serde_json::from_str(json).unwrap();
        assert!(config.events.contains_key(&HookEvent::PreToolUse));
    }
}
