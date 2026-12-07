use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::IsTerminal;

use anyhow::{bail, Context, Result};
use biorouter::config::Config;
use biorouter::providers::base::ConfigKey;
use biorouter::providers::coding_agent::{
    configure_native_profile_terminal, discovery::resolve_configured, CodingAgentKind,
};
use biorouter::providers::provider_profile_metadata;
use biorouter::providers::provider_profiles::{
    account_names, clean_account_name, create_account, delete_profile, get_profile, list_profiles,
    parse_profile_selector, profile_config_keys, provision_native_home, rename_account,
    save_profile, ProfileError, ProviderProfile,
};
use biorouter::providers::setup_fields::FieldPlace;
use clap::Subcommand;
use serde::Serialize;
use zeroize::Zeroizing;

use super::needs_terminal;
use super::{print_line, TextOrJson};

#[derive(Subcommand)]
pub(crate) enum ProfileCommand {
    /// List saved provider profiles
    List {
        #[arg(long, value_enum, default_value = "text")]
        format: TextOrJson,
    },
    /// Create or update a provider profile
    Set {
        /// `provider@alias`, or a bare provider id with `--name` to derive the alias from it
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
        /// Read an object of configuration key/value strings from stdin
        #[arg(long)]
        stdin: bool,
        /// The account's name, shown in pickers, chips and errors ("Lab")
        #[arg(long)]
        name: Option<String>,
    },
    /// Rename an account, or name a provider's main account (its bare provider id)
    Rename {
        #[arg(value_name = "PROVIDER@ALIAS|PROVIDER")]
        target: String,
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Remove a saved provider profile
    Remove {
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
    },
    /// Sign in with the native Claude Code or Codex CLI
    Login {
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
    },
    /// Run the native Claude Code or Codex CLI using this profile
    Exec {
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
        #[arg(last = true, value_name = "ARGS")]
        args: Vec<OsString>,
    },
}

pub(crate) async fn handle_profile(command: ProfileCommand) -> Result<()> {
    match command {
        ProfileCommand::List { format } => list(format),
        ProfileCommand::Set {
            selector,
            stdin,
            name,
        } => {
            set(
                needs_terminal::in_agent_shell(),
                &selector,
                stdin,
                name.as_deref(),
            )
            .await
        }
        ProfileCommand::Rename { target, name } => {
            rename(needs_terminal::in_agent_shell(), &target, &name).await
        }
        ProfileCommand::Remove { selector } => remove(needs_terminal::in_agent_shell(), &selector),
        ProfileCommand::Login { selector } => login(&selector),
        ProfileCommand::Exec { selector, args } => exec(&selector, args),
    }
}

#[derive(Serialize)]
struct ProfileSummary {
    selector: String,
    provider: String,
    alias: String,
    /// The name the person gave the account, if any.
    name: Option<String>,
    is_default: bool,
}

fn list(format: TextOrJson) -> Result<()> {
    let default = Config::global().get_biorouter_provider().ok();
    let names = account_names();
    let summaries: Vec<_> = list_profiles()?
        .into_iter()
        .map(|profile| {
            let selector = profile.selector();
            ProfileSummary {
                is_default: default.as_deref() == Some(&selector),
                name: names.of(&profile).map(str::to_string),
                selector,
                provider: profile.provider,
                alias: profile.alias,
            }
        })
        .collect();
    if format == TextOrJson::Json {
        print_line(serde_json::to_string_pretty(&summaries)?);
    } else if summaries.is_empty() {
        print_line("No provider profiles saved.");
    } else {
        for profile in summaries {
            let name = profile
                .name
                .map(|name| format!("  {name}"))
                .unwrap_or_default();
            let suffix = if profile.is_default { " (default)" } else { "" };
            print_line(format!("{}{name}{suffix}", profile.selector));
        }
    }
    for (provider, name) in &names.main {
        if format == TextOrJson::Text {
            print_line(format!("{provider} (main account)  {name}"));
        }
    }
    Ok(())
}

/// Every write verb refuses in an agent's own shell, whatever the provider: a model's
/// `developer__shell` must not add, rename or remove an account without a card.
fn refuse_in_agent_shell(agent_shell: bool) -> Result<()> {
    needs_terminal::require(
        !agent_shell,
        "Change provider accounts yourself in a terminal on this computer.",
    )?;
    Ok(())
}

/// A provider's display name, for "You already have a Claude Code account named Lab.".
async fn provider_display(provider: &str) -> Result<String> {
    Ok(provider_profile_metadata(provider).await?.display_name)
}

async fn rename(agent_shell: bool, target: &str, name: &str) -> Result<()> {
    refuse_in_agent_shell(agent_shell)?;
    let provider = match parse_profile_selector(target)? {
        Some((provider, _)) => provider,
        None => target,
    };
    let display = provider_display(provider).await?;
    let name = clean_account_name(name)?;
    rename_account(target, &display, &name)?;
    print_line(format!("Named {target} {name}."));
    Ok(())
}

async fn set(agent_shell: bool, selector: &str, stdin: bool, name: Option<&str>) -> Result<()> {
    refuse_in_agent_shell(agent_shell)?;
    let name = name.map(clean_account_name).transpose()?;
    let (provider, alias) = match (parse_profile_selector(selector)?, &name) {
        (Some((provider, alias)), _) => (provider, Some(alias)),
        (None, Some(_)) => (selector, None),
        (None, None) => bail!(
            "Give the account as provider@alias, or name it: `biorouter models profile set {selector} --name <name>`."
        ),
    };
    let metadata = provider_profile_metadata(provider).await?;
    let keys = profile_config_keys(provider, &metadata.config_keys);

    let values = if keys.is_empty() && !stdin {
        BTreeMap::new()
    } else if stdin {
        needs_terminal::require(
            !std::io::stdin().is_terminal(),
            "Redirect a JSON object into `biorouter models profile set --stdin`.",
        )?;
        let raw = super::configure::read_secret_input(std::io::stdin().lock())?;
        parse_values(&raw)?
    } else {
        needs_terminal::require(
            needs_terminal::prompt_can_run(),
            "Use a terminal to enter profile settings, or supply a JSON object with `--stdin`.",
        )?;
        let existing = match alias.map(|_| get_profile(selector)) {
            Some(Ok(profile)) => Some(profile),
            None | Some(Err(ProfileError::NotFound)) => None,
            Some(Err(error)) => return Err(error.into()),
        };
        prompt_values(selector, &keys, existing.as_ref())?
    };
    let profile = match (alias, name.as_deref()) {
        (None, Some(name)) => {
            create_account(provider, &metadata.display_name, name, &keys, values)?
        }
        (Some(alias), name) => {
            let profile = save_profile(provider, alias, &keys, values)?;
            if let Some(name) = name {
                rename_account(&profile.selector(), &metadata.display_name, name)?;
            }
            profile
        }
        (None, None) => unreachable!("a bare provider id was refused above without a name"),
    };
    let selector = profile.selector();
    match name {
        Some(name) => print_line(format!("Saved {selector} as {name}.")),
        None => print_line(format!("Saved {selector}.")),
    }
    if CodingAgentKind::from_provider_id(provider).is_some() {
        print_line(format!(
            "Sign in with `biorouter models profile login {selector}`."
        ));
    }
    Ok(())
}

fn parse_values(raw: &[u8]) -> Result<BTreeMap<String, String>> {
    serde_json::from_slice(raw)
        .map_err(|_| anyhow::anyhow!("stdin must be a JSON object with string values."))
}

/// Where a key sits in the setup, by the first setup's rule when the listing did not
/// annotate it.
fn place_of(key: &ConfigKey) -> FieldPlace {
    key.place
        .unwrap_or(if key.required && key.default.is_none() {
            FieldPlace::Main
        } else {
            FieldPlace::Advanced
        })
}

/// Asks what the desktop's account dialog asks, from the same list of setup fields:
/// the Main fields, then the Advanced ones only when the person wants to change them
/// (all of them open when nothing is Main), and never a Hidden one.
fn prompt_values(
    selector: &str,
    keys: &[ConfigKey],
    existing: Option<&ProviderProfile>,
) -> Result<BTreeMap<String, String>> {
    let asked: Vec<&ConfigKey> = keys
        .iter()
        .filter(|key| place_of(key) != FieldPlace::Hidden)
        .collect();
    let any_main = asked.iter().any(|key| place_of(key) == FieldPlace::Main);
    let (main, advanced): (Vec<&ConfigKey>, Vec<&ConfigKey>) = asked
        .into_iter()
        .partition(|key| !any_main || place_of(key) == FieldPlace::Main);
    let mut values = BTreeMap::new();
    for key in main {
        prompt_one(selector, key, existing, &mut values)?;
    }
    if !advanced.is_empty()
        && cliclack::confirm(format!("Change advanced settings for {selector}?"))
            .initial_value(false)
            .interact()?
    {
        for key in advanced {
            prompt_one(selector, key, existing, &mut values)?;
        }
    }
    Ok(values)
}

fn prompt_one(
    selector: &str,
    key: &ConfigKey,
    existing: Option<&ProviderProfile>,
    values: &mut BTreeMap<String, String>,
) -> Result<()> {
    let prompt = format!("{} for {selector}", key.name);
    let saved_value = existing.and_then(|profile| profile.settings.get(&key.name));
    let saved_secret =
        existing.is_some_and(|profile| profile.configured_secrets.contains(&key.name));
    let optional = !key.required || key.default.is_some() || saved_value.is_some() || saved_secret;
    let value = if key.secret {
        let mut field = cliclack::password(prompt).mask('▪');
        if optional {
            field = field.allow_empty();
        }
        field.interact()?
    } else {
        let mut field = cliclack::input(prompt);
        if let Some(example) = saved_value
            .or(key.default.as_ref())
            .or(key.placeholder.as_ref())
        {
            field = field.placeholder(example);
        }
        if optional {
            field = field.required(false);
        }
        field.interact()?
    };
    let value = Zeroizing::new(value);
    let value = value.trim();
    if !value.is_empty() {
        values.insert(key.name.clone(), value.to_owned());
    }
    Ok(())
}

fn remove(agent_shell: bool, selector: &str) -> Result<()> {
    refuse_in_agent_shell(agent_shell)?;
    match delete_profile(selector) {
        Err(ProfileError::InUse) => {
            bail!(
                "Choose a different default, worker or Crew task model before removing {selector}."
            );
        }
        result => result?,
    }
    print_line(format!("Removed {selector}."));
    Ok(())
}

fn get_native_profile(selector: &str) -> Result<(ProviderProfile, CodingAgentKind)> {
    let profile = match get_profile(selector) {
        Err(ProfileError::NotFound) => {
            bail!("Create {selector} with `biorouter models profile set {selector}` first.");
        }
        result => result?,
    };
    let kind = CodingAgentKind::from_provider_id(&profile.provider)
        .ok_or_else(|| anyhow::anyhow!("{selector} does not use a native sign-in CLI."))?;
    Ok((profile, kind))
}

fn login(selector: &str) -> Result<()> {
    needs_terminal::require(
        !needs_terminal::in_agent_shell(),
        "Sign in to the provider profile yourself on this computer.",
    )?;
    let (profile, kind) = get_native_profile(selector)?;
    let args: &[&str] = match kind {
        CodingAgentKind::ClaudeCode => &["auth", "login"],
        CodingAgentKind::Codex => &["login"],
    };
    run_native(&profile, kind, args.iter().copied().map(OsString::from))
}

fn exec(selector: &str, args: Vec<OsString>) -> Result<()> {
    needs_terminal::require(
        !needs_terminal::in_agent_shell(),
        "Open the provider profile from your own terminal.",
    )?;
    let (profile, kind) = get_native_profile(selector)?;
    run_native(&profile, kind, args)
}

fn run_native(
    profile: &ProviderProfile,
    kind: CodingAgentKind,
    args: impl IntoIterator<Item = OsString>,
) -> Result<()> {
    let home = provision_native_home(profile)?.context("The profile has no native account home")?;
    let executable = resolve_configured(kind).ok_or_else(|| {
        anyhow::anyhow!("{}. {}", kind.not_installed_summary(), kind.install_hint())
    })?;
    let mut command =
        configure_native_profile_terminal(tokio::process::Command::new(executable), kind, &home);
    command.args(args);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec()).context("Could not start the native provider CLI")
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .context("Could not start the native provider CLI")?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_values, place_of, remove, rename, set};
    use crate::commands::needs_terminal::NeedsTerminal;
    use biorouter::providers::base::ConfigKey;
    use biorouter::providers::provider_profiles::{account_names, get_profile, ProfileError};
    use biorouter::providers::setup_fields::FieldPlace;

    /// `set` (with or without `--name`), `rename` and `remove` refuse in an agent's shell, for
    /// Claude Code as for a key provider, and change nothing.
    #[tokio::test]
    async fn every_write_verb_refuses_in_an_agent_shell() {
        let selector = "claude_code@agent-shell-test";
        let refusals = [
            set(true, selector, false, None).await,
            set(true, "claude_code", false, Some("Agent shell test")).await,
            set(true, "openai@agent-shell-test", true, None).await,
            rename(true, "claude_code", "Agent shell test").await,
            rename(true, selector, "Agent shell test").await,
            remove(true, selector),
        ];
        for refusal in refusals {
            let error = refusal.unwrap_err();
            assert!(
                error.downcast_ref::<NeedsTerminal>().is_some(),
                "not the agent-shell refusal: {error}"
            );
        }
        assert!(matches!(get_profile(selector), Err(ProfileError::NotFound)));
        assert!(matches!(
            get_profile("claude_code@agent-shell-test-2"),
            Err(ProfileError::NotFound)
        ));
        let names = account_names();
        assert!(!names.main.values().any(|name| name == "Agent shell test"));
        assert!(!names
            .accounts
            .values()
            .any(|name| name == "Agent shell test"));
    }

    /// At a person's terminal, a named account is created with a slug derived from its name,
    /// renamed in place and removed.
    #[tokio::test]
    async fn a_person_names_renames_and_removes_an_account() {
        set(false, "claude_code", false, Some("Cli Name Test"))
            .await
            .unwrap();
        let profile = get_profile("claude_code@cli-name-test").unwrap();
        assert_eq!(account_names().of(&profile), Some("Cli Name Test"));
        let refused = set(false, "claude_code", false, Some("cli name test")).await;
        rename(false, &profile.selector(), "Cli Name Test Two")
            .await
            .unwrap();
        let renamed = account_names();
        remove(false, &profile.selector()).unwrap();
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("already have a Claude Code account"),
            "a taken name is refused"
        );
        assert_eq!(renamed.of(&profile), Some("Cli Name Test Two"));
        assert!(matches!(
            get_profile(&profile.selector()),
            Err(ProfileError::NotFound)
        ));
        assert!(!account_names()
            .accounts
            .contains_key(&profile.id.to_string()));
    }

    /// The terminal places a field where the desktop does: by the annotation the
    /// listing carries, or by the first setup's rule.
    #[test]
    fn the_terminal_asks_what_the_dialog_asks() {
        let mut hidden = ConfigKey::new("EXAMPLE_DEPLOYMENT", true, false, None);
        hidden.place = Some(FieldPlace::Hidden);
        assert_eq!(place_of(&hidden), FieldPlace::Hidden);
        assert_eq!(
            place_of(&ConfigKey::new("EXAMPLE_KEY", true, true, None)),
            FieldPlace::Main
        );
        assert_eq!(
            place_of(&ConfigKey::new(
                "EXAMPLE_HOST",
                true,
                false,
                Some("https://example.test")
            )),
            FieldPlace::Advanced
        );
    }

    #[test]
    fn stdin_parse_errors_do_not_echo_input() {
        let error = parse_values(br#"{"secret-example": ["private-example"]}"#)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("example"));
        assert_eq!(
            parse_values(br#"{"KEY": "example=value"}"#).unwrap()["KEY"],
            "example=value"
        );
    }
}
