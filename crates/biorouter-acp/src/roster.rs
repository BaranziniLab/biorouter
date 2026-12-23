//! Which extensions a chat has: what the person's profile allows, cut to what the chat itself
//! kept, and what the person is told when one does not start.

use anyhow::{bail, Result};
use biorouter::agents::extension::ExtensionError;
use biorouter::agents::extension_limit::{name_is, ExtensionLimit};
use biorouter::agents::extension_manager::resolve_bundled_extension;
use biorouter::agents::ExtensionConfig;
use biorouter::guardrails::secret_output::redact_text;
use biorouter::session::extension_data::{EnabledExtensionsState, ExtensionState};
use biorouter::session::session_manager::SessionType;
use biorouter::session::Session;
use std::collections::HashMap;

/// The extensions a new chat may have, before any limit.
#[derive(Clone)]
pub(crate) enum Profile {
    /// Those switched on in the person's configuration, read again for every chat, so a switch
    /// in the app reaches the next one.
    Configured,
    Fixed(Vec<ExtensionConfig>),
}

impl Profile {
    /// What a chat may load now: the profile, narrowed by `limit` and never widened.
    pub(crate) fn allowed(&self, limit: Option<&ExtensionLimit>) -> Vec<ExtensionConfig> {
        let mut extensions = match self {
            Self::Configured => biorouter::config::get_enabled_extensions(),
            Self::Fixed(extensions) => extensions.clone(),
        };
        extensions.retain(|config| limit.is_none_or(|limit| limit.allows(config)));
        extensions
    }
}

/// The limit for `--only-extensions`. A name that is no extension at all is a typing mistake,
/// and a shorter list than the person meant is hard to notice, so it stops the start.
pub(crate) fn limit_of(names: Vec<String>, known: &[ExtensionConfig]) -> Result<ExtensionLimit> {
    let limit = ExtensionLimit::new(names);
    for name in limit.names() {
        if !known.iter().any(|config| name_is(name, config))
            && resolve_bundled_extension(name).is_none()
        {
            let mut keys: Vec<String> = known.iter().map(ExtensionConfig::key).collect();
            keys.sort();
            bail!(
                "--only-extensions: Biorouter has no extension named '{name}'. It has: {}",
                keys.join(", ")
            );
        }
    }
    Ok(limit)
}

/// One chat's extensions.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Roster {
    pub(crate) load: Vec<ExtensionConfig>,
    /// The chat's own that this process may not load now. They stay in its saved roster.
    pub(crate) held_back: Vec<ExtensionConfig>,
}

/// The extensions `chat` opens with. A new chat, or one saved before chats kept their own, has
/// all of `allowed`. Any other keeps the choices saved with it, as far as `allowed` still goes.
pub(crate) fn of(chat: Option<&Session>, allowed: Vec<ExtensionConfig>) -> Roster {
    let saved = chat.and_then(|chat| {
        let saved = EnabledExtensionsState::from_extension_data(&chat.extension_data)?;
        Some((saved, chat.session_type))
    });
    match saved {
        Some((saved, kind)) => cut(saved, kind, allowed),
        None => Roster {
            load: allowed,
            held_back: Vec::new(),
        },
    }
}

fn cut(saved: EnabledExtensionsState, kind: SessionType, allowed: Vec<ExtensionConfig>) -> Roster {
    let added_since = saved.backfill(&allowed, kind);
    let saved = saved.extensions;
    let find = |list: &[ExtensionConfig], key: &str| {
        list.iter().find(|config| config.key() == key).cloned()
    };
    let load: Vec<_> = allowed
        .into_iter()
        .filter_map(|config| {
            let key = config.key();
            match find(&saved, &key) {
                Some(kept) => with_fewer_tools(config, kept),
                None => find(&added_since, &key),
            }
        })
        .collect();
    let held_back = saved
        .into_iter()
        .filter(|config| find(&load, &config.key()).is_none())
        .collect();
    Roster { load, held_back }
}

fn tool_list(config: &mut ExtensionConfig) -> Option<&mut Vec<String>> {
    match config {
        ExtensionConfig::Sse { .. } => None,
        ExtensionConfig::StreamableHttp {
            available_tools, ..
        }
        | ExtensionConfig::Stdio {
            available_tools, ..
        }
        | ExtensionConfig::Builtin {
            available_tools, ..
        }
        | ExtensionConfig::Platform {
            available_tools, ..
        }
        | ExtensionConfig::Frontend {
            available_tools, ..
        }
        | ExtensionConfig::InlinePython {
            available_tools, ..
        } => Some(available_tools),
    }
}

/// `config` as the profile has it now, with only the tools the chat kept too. An empty list
/// stands for every tool, so two lists with nothing in common leave the extension out.
fn with_fewer_tools(
    mut config: ExtensionConfig,
    mut kept: ExtensionConfig,
) -> Option<ExtensionConfig> {
    let (Some(tools), Some(kept)) = (tool_list(&mut config), tool_list(&mut kept)) else {
        return Some(config);
    };
    if tools.is_empty() {
        tools.append(kept);
    } else if !kept.is_empty() {
        tools.retain(|tool| kept.contains(tool));
        if tools.is_empty() {
            return None;
        }
    }
    Some(config)
}

/// An extension a chat should have and does not, because it did not start.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Failure {
    pub(crate) name: String,
    why: String,
}

impl Failure {
    pub(crate) fn new(name: String, error: &ExtensionError) -> Self {
        Self {
            name,
            why: reason(error),
        }
    }
}

/// Why, in a few words. What a program printed stays in the log: it can hold anything.
fn reason(error: &ExtensionError) -> String {
    let own = match error {
        ExtensionError::ProcessExit(_) => return "its program stopped while starting".into(),
        ExtensionError::IoError(_) => return "its program could not be started".into(),
        ExtensionError::InitializeError(_)
        | ExtensionError::Client(_)
        | ExtensionError::TaskJoinError(_) => return "it did not answer".into(),
        ExtensionError::ConfigError(own) | ExtensionError::SetupError(own) => own,
    };
    let own = redact_text(own).map_or_else(|| own.clone(), |(shown, _)| shown);
    let first = own.lines().next().unwrap_or_default().trim();
    let mut short: String = first.chars().take(200).collect();
    if short.len() < first.len() {
        short.push_str("...");
    }
    if short.is_empty() {
        short.push_str("it could not be set up");
    }
    short
}

/// The failures already said in this process, by extension, so each is said once.
#[derive(Default)]
pub(crate) struct Told(std::sync::Mutex<HashMap<String, String>>);

impl Told {
    /// `name` started, so a later failure is news again.
    pub(crate) fn started(&self, name: &str) {
        self.0.lock().unwrap().remove(name);
    }

    /// One notice for the failures nobody has been told of.
    pub(crate) fn notice(&self, failures: Vec<Failure>) -> Option<String> {
        const WHERE: &str = "You can check it on the Extensions page of the Biorouter app.";
        let mut told = self.0.lock().unwrap();
        let news: Vec<Failure> = failures
            .into_iter()
            .filter(|failure| {
                told.insert(failure.name.clone(), failure.why.clone())
                    .is_none_or(|before| before != failure.why)
            })
            .collect();
        match news.as_slice() {
            [] => None,
            [Failure { name, why }] => Some(format!(
                "**{name}** did not start, so this chat does not have its tools: {}. {WHERE}",
                why.trim_end_matches('.')
            )),
            several => {
                let rows: Vec<String> = several
                    .iter()
                    .map(|Failure { name, why }| format!("- **{name}**: {why}"))
                    .collect();
                Some(format!(
                    "These extensions did not start, so this chat does not have their \
                     tools:\n\n{}\n\n{}",
                    rows.join("\n"),
                    WHERE.replace(" it ", " them ")
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, tools: &[&str]) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            name: name.into(),
            description: String::new(),
            cmd: "invented".into(),
            args: vec![],
            envs: Default::default(),
            env_keys: vec![],
            timeout: None,
            bundled: None,
            available_tools: tools.iter().map(ToString::to_string).collect(),
        }
    }

    fn reopened(saved: Vec<ExtensionConfig>, allowed: Vec<ExtensionConfig>) -> Roster {
        cut(
            EnabledExtensionsState::new(saved),
            SessionType::User,
            allowed,
        )
    }

    fn names(list: &[ExtensionConfig]) -> Vec<String> {
        list.iter().map(ExtensionConfig::name).collect()
    }

    #[test]
    fn a_chat_keeps_its_own_choices_inside_what_is_allowed() {
        let allowed = || vec![server("one", &[]), server("two", &[]), server("new", &[])];

        assert_eq!(names(&of(None, allowed()).load), ["one", "two", "new"]);

        let roster = reopened(vec![server("two", &[]), server("off", &[])], allowed());
        assert_eq!(names(&roster.load), ["two"]);
        assert_eq!(names(&roster.held_back), ["off"]);

        assert_eq!(
            reopened(vec![], allowed()),
            Roster::default(),
            "every extension switched off in the chat"
        );
    }

    #[test]
    fn neither_the_profile_nor_the_chat_widens_the_others_tool_list() {
        for (profile, saved, expected) in [
            (&["a", "b"][..], &[][..], Some(&["a", "b"][..])),
            (&[], &["b"], Some(&["b"])),
            (&["a", "b"], &["b", "c"], Some(&["b"])),
            (&["a"], &["c"], None),
        ] {
            let roster = reopened(vec![server("one", saved)], vec![server("one", profile)]);
            assert_eq!(
                roster.load,
                expected
                    .map(|tools| server("one", tools))
                    .into_iter()
                    .collect::<Vec<_>>(),
                "{profile:?} with {saved:?}"
            );
            assert_eq!(roster.held_back.len(), usize::from(expected.is_none()));
        }
    }

    #[test]
    fn an_unknown_name_stops_the_start_and_says_what_there_is() {
        let known = [server("spoke", &[]), server("My Server", &[])];
        let error = limit_of(vec!["spoke".into(), "spok".into()], &known)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no extension named 'spok'"), "{error}");
        assert!(error.contains("myserver, spoke"), "{error}");

        let limit = limit_of(vec!["my server".into(), "memory".into()], &known).unwrap();
        assert!(limit.allows(&known[1]));
        assert!(!limit.allows(&known[0]));
        let nothing = limit_of(vec![String::new()], &known).unwrap();
        assert!(Profile::Fixed(known.to_vec())
            .allowed(Some(&nothing))
            .is_empty());
    }

    #[test]
    fn a_failure_is_said_once_and_again_after_a_good_start() {
        let told = Told::default();
        let failure =
            |why: &str| Failure::new("spoke".into(), &ExtensionError::SetupError(why.to_owned()));
        let first = told.notice(vec![failure("no passcode")]).unwrap();
        assert!(first.contains("**spoke** did not start"), "{first}");
        assert!(first.contains("no passcode"), "{first}");
        assert_eq!(told.notice(vec![failure("no passcode")]), None);
        assert!(told.notice(vec![failure("no network")]).is_some());
        told.started("spoke");
        assert!(told.notice(vec![failure("no network")]).is_some());

        let other = Failure::new("other".into(), &std::io::Error::other("x").into());
        let both = told.notice(vec![failure("changed"), other]).unwrap();
        assert!(both.contains("- **spoke**: changed"), "{both}");
        assert!(
            both.contains("- **other**: its program could not"),
            "{both}"
        );
        assert!(both.contains("You can check them on"), "{both}");
    }

    #[test]
    fn a_reason_is_one_short_line_without_a_credential() {
        let secret = format!("{}{}", "AKIA", "FAKEFAKEFAKE0000");
        let error = ExtensionError::SetupError(format!("refused {secret}\n{}", "x".repeat(400)));
        let shown = Failure::new("spoke".into(), &error).why;
        assert!(!shown.contains(&secret), "{shown}");
        assert!(!shown.contains('\n'));
        let long = ExtensionError::ConfigError("y".repeat(400));
        assert_eq!(reason(&long).chars().count(), 203);
    }
}
