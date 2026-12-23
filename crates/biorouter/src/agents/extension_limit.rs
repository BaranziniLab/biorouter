//! The extensions an agent may hold, named once when it is built.
//!
//! `biorouter acp --only-extensions a,b` is the one thing that sets it. The limit
//! lives on [`crate::agents::AgentConfig`], so a subagent holds the limit of the
//! chat that started it, and [`crate::agents::ExtensionManager`] asks it at every
//! door that adds an extension: the profile, a saved chat, `manage_extensions`,
//! `/ext:` and the workspace tools. It only takes away. An MCP server the client
//! passes with a chat is the client's own and is not judged here.

use super::extension_manager::{normalize, resolve_bundled_extension};
use super::ExtensionConfig;
use crate::config::extension_renames::current_key;
use crate::config::extensions::name_to_key;

/// A fixed list of extension names. An empty list allows none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionLimit {
    names: Vec<String>,
}

impl ExtensionLimit {
    /// `names` as a person writes them: an extension's name or id, or the label of a
    /// capability Biorouter ships ("Biorouter Copilot"). Blank names are skipped.
    pub fn new<S: Into<String>>(names: impl IntoIterator<Item = S>) -> Self {
        Self {
            names: names
                .into_iter()
                .map(Into::into)
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect(),
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// Whether the list names `config`, under any id the extension has had.
    pub fn allows(&self, config: &ExtensionConfig) -> bool {
        self.names.iter().any(|name| name_is(name, config))
    }

    /// Whether the list names the capability Biorouter ships under `key`.
    pub(crate) fn allows_bundled(&self, key: &str) -> bool {
        self.names.iter().any(|name| {
            normalize(&name_to_key(name)) == key
                || resolve_bundled_extension(name).is_some_and(|target| target.key() == key)
        })
    }

    /// What a refused add answers, to the agent and in the log.
    pub(crate) fn refusal(name: &str) -> String {
        format!(
            "'{name}' cannot be added. Biorouter was started here with a fixed list of \
             extensions, and '{name}' is not on it. Only the person can change that list."
        )
    }
}

/// Whether `name`, as a person writes it, is `config`.
pub fn name_is(name: &str, config: &ExtensionConfig) -> bool {
    let named = normalize(&name_to_key(name));
    let key = normalize(&config.key());
    current_key(&named) == current_key(&key)
        || resolve_bundled_extension(name).is_some_and(|target| target.matches_config(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{Agent, AgentConfig, ExtensionManager};
    use crate::config::{BioRouterMode, PermissionManager};
    use crate::session::SessionManager;
    use std::sync::Arc;

    fn stdio(name: &str) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            name: name.to_owned(),
            description: String::new(),
            cmd: "true".to_owned(),
            args: Vec::new(),
            envs: Default::default(),
            env_keys: Vec::new(),
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        }
    }

    fn platform(name: &str) -> ExtensionConfig {
        ExtensionConfig::Platform {
            name: name.to_owned(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        }
    }

    fn agent(dir: &std::path::Path, names: &[&str]) -> Agent {
        Agent::with_config(
            AgentConfig::new(
                Arc::new(SessionManager::new(dir.join("data"))),
                Arc::new(PermissionManager::new(dir.join("config"))),
                None,
                BioRouterMode::Auto,
            )
            .with_extension_limit(ExtensionLimit::new(names.iter().copied())),
        )
    }

    #[test]
    fn a_name_matches_the_way_a_person_writes_it() {
        let limit = ExtensionLimit::new(["My Server", " todo ", "", "Biorouter Copilot"]);
        assert_eq!(limit.names().count(), 3, "a blank name names nothing");
        assert!(limit.allows(&stdio("myserver")));
        assert!(limit.allows(&stdio("My Server")));
        assert!(limit.allows(&platform("todo")));
        assert!(limit.allows(&ExtensionConfig::Builtin {
            name: "computercontroller".to_owned(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: Vec::new(),
        }));
        assert!(!limit.allows(&stdio("server")));
        assert!(!limit.allows(&platform("workspace")));
        assert!(!ExtensionLimit::new(Vec::<String>::new()).allows(&platform("todo")));
    }

    /// An extension Biorouter renamed is one extension under either id.
    #[test]
    fn a_renamed_extension_is_named_by_either_id() {
        let renames = crate::config::extension_renames::renames();
        assert!(!renames.is_empty());
        for rename in renames {
            for name in [&rename.from, &rename.to] {
                let limit = ExtensionLimit::new([name.as_str()]);
                assert!(limit.allows(&stdio(&rename.from)), "{name}");
                assert!(limit.allows(&stdio(&rename.to)), "{name}");
            }
        }
    }

    #[tokio::test]
    async fn every_door_that_adds_an_extension_asks_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent(dir.path(), &["todo"]);
        let manager: &Arc<ExtensionManager> = &agent.extension_manager;

        agent.add_extension(platform("todo")).await.unwrap();
        for error in [
            agent.add_extension(platform("skills")).await.unwrap_err(),
            manager.add_extension(platform("skills")).await.unwrap_err(),
            manager
                .add_extension_auto_injected(platform("workspace"))
                .await
                .unwrap_err(),
            agent
                .add_extension(ExtensionConfig::Frontend {
                    name: "page".to_owned(),
                    description: String::new(),
                    tools: Vec::new(),
                    instructions: None,
                    bundled: None,
                    available_tools: Vec::new(),
                })
                .await
                .unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("is not on it"),
                "not the limit's refusal: {error}"
            );
        }
        assert_eq!(manager.list_extensions().await.unwrap(), vec!["todo"]);
    }

    /// A subagent is built from a copy of its parent's config, so it holds the limit.
    #[tokio::test]
    async fn a_copy_of_the_config_keeps_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let parent = agent(dir.path(), &["todo"]);
        let child = Agent::with_config(parent.config.clone());
        child.add_extension(platform("todo")).await.unwrap();
        assert!(child.add_extension(platform("skills")).await.is_err());
    }
}
