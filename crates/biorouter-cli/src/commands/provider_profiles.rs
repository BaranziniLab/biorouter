use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::IsTerminal;

use anyhow::{bail, Context, Result};
use biorouter::config::Config;
use biorouter::model_setup::{reduce_address, AddressStanding};
use biorouter::providers::base::ConfigKey;
use biorouter::providers::coding_agent::accounts::{
    self, AccountError, CodingAgentAccount, CodingAgentAccountState, SignOut,
};
use biorouter::providers::coding_agent::{
    configure_native_profile_terminal, discovery::resolve_configured, CodingAgentKind,
};
use biorouter::providers::provider_profile_metadata;
use biorouter::providers::provider_profiles::{
    account_names, clean_account_name, create_account, get_profile, list_profiles,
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
    /// Remove a saved provider profile (a Claude Code or Codex account is signed out first)
    Remove {
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
        /// Remove a Claude Code or Codex account even though it could not be signed out
        #[arg(long)]
        anyway: bool,
    },
    /// Sign a Claude Code or Codex account out on this computer
    Logout {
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
        ProfileCommand::List { format } => list(format).await,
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
        ProfileCommand::Remove { selector, anyway } => {
            remove(needs_terminal::in_agent_shell(), &selector, anyway).await
        }
        ProfileCommand::Logout { selector } => {
            logout(needs_terminal::in_agent_shell(), &selector).await
        }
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
    /// A Claude Code or Codex account's sign-in, read now. The address is whole only at a
    /// person's terminal; in an agent's shell it is the hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<CodingAgentAccount>,
}

/// "signed in as a…@example.com · max", for a row of `list`.
fn sign_in_words(status: &CodingAgentAccount) -> String {
    let who = status.address.as_ref().or(status.hint.as_ref());
    let mut words = match status.state {
        CodingAgentAccountState::SignedIn => match who {
            Some(who) => format!("signed in as {who}"),
            None => "signed in".to_string(),
        },
        CodingAgentAccountState::SignedInApiKey => "signed in with an API key".to_string(),
        CodingAgentAccountState::NotSignedIn => "not signed in".to_string(),
        CodingAgentAccountState::NotInstalled => "not installed".to_string(),
        CodingAgentAccountState::NotChecked | CodingAgentAccountState::Unknown => {
            "sign-in unknown".to_string()
        }
    };
    if let Some(plan) = status
        .plan
        .as_ref()
        .filter(|_| status.state == CodingAgentAccountState::SignedIn)
    {
        words.push_str(&format!(" · {plan}"));
    }
    if let Some(other) = &status.same_account_as {
        words.push_str(&format!(" (same account as {other})"));
    }
    words
}

async fn list(format: TextOrJson) -> Result<()> {
    let default = Config::global().get_biorouter_provider().ok();
    let names = account_names();
    let standing = if needs_terminal::in_agent_shell() {
        AddressStanding::Other
    } else {
        AddressStanding::Person
    };
    let sign_ins: BTreeMap<String, CodingAgentAccount> = accounts::list_for_page()
        .await
        .into_iter()
        .map(|row| (row.account.clone(), reduce_address(row, standing)))
        .collect();
    let summaries: Vec<_> = list_profiles()?
        .into_iter()
        .map(|profile| {
            let selector = profile.selector();
            ProfileSummary {
                is_default: default.as_deref() == Some(&selector),
                name: names.of(&profile).map(str::to_string),
                sign_in: sign_ins.get(&selector).cloned(),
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
            let sign_in = profile
                .sign_in
                .as_ref()
                .map(|status| format!("  {}", sign_in_words(status)))
                .unwrap_or_default();
            print_line(format!("{}{name}{suffix}{sign_in}", profile.selector));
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
        // The folder exists from the start, so the account reads "not signed in", never unknown.
        provision_native_home(&profile)?;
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

/// Remove an account through the one removal every door uses: a Claude Code or Codex account
/// is signed out first, then its definition, folder and name go.
async fn remove(agent_shell: bool, selector: &str, anyway: bool) -> Result<()> {
    refuse_in_agent_shell(agent_shell)?;
    let sign_out = if anyway {
        SignOut::Skip
    } else {
        SignOut::First
    };
    match accounts::remove_account(selector, sign_out).await {
        Err(AccountError::Profile(ProfileError::InUse)) => {
            bail!(
                "Choose a different default, worker or Crew task model before removing {selector}."
            );
        }
        Err(error) if error.may_remove_anyway() => {
            bail!(
                "{error} To remove {selector} without signing it out, run `biorouter models profile remove {selector} --anyway`. The sign-in may keep working until it ends; you can end it from the vendor's account settings."
            );
        }
        result => result?,
    }
    print_line(format!("Removed {selector}."));
    Ok(())
}

/// Sign a stored Claude Code or Codex account out with the vendor's own command, under the
/// account's folder. A main account is refused: it is the person's to sign out.
async fn logout(agent_shell: bool, selector: &str) -> Result<()> {
    refuse_in_agent_shell(agent_shell)?;
    let status = accounts::sign_out(selector).await?;
    print_line(format!(
        "{}: {}.",
        status.display_name,
        sign_in_words(&status)
    ));
    Ok(())
}

/// Said when `login` runs in a terminal marked as an agent's shell.
const LOGIN_IN_AGENT_SHELL: &str = "This terminal is marked as an agent's shell (BIOROUTER_TERMINAL is set). If Biorouter itself was started from an agent's shell, quit it and start it from the Dock or your own terminal.";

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
    needs_terminal::require(!needs_terminal::in_agent_shell(), LOGIN_IN_AGENT_SHELL)?;
    let (profile, kind) = get_native_profile(selector)?;
    let args: &[&str] = match kind {
        CodingAgentKind::ClaudeCode => &["auth", "login"],
        CodingAgentKind::Codex => &["login"],
    };
    run_native_in(
        &profile,
        kind,
        args.iter().copied().map(OsString::from),
        true,
    )
}

fn exec(selector: &str, args: Vec<OsString>) -> Result<()> {
    needs_terminal::require(
        !needs_terminal::in_agent_shell(),
        "Open the provider profile from your own terminal.",
    )?;
    let (profile, kind) = get_native_profile(selector)?;
    run_native_in(&profile, kind, args, false)
}

/// Run the account's vendor CLI with its folder selected. A sign-in (`login`) runs from the
/// account folder as its working folder, so a project's `.claude` or `.codex` settings in the
/// person's current folder cannot reach it, and clears the sign-out marker so a refreshed token
/// is saved again.
fn run_native_in(
    profile: &ProviderProfile,
    kind: CodingAgentKind,
    args: impl IntoIterator<Item = OsString>,
    sign_in: bool,
) -> Result<()> {
    let home = provision_native_home(profile)?.context("The profile has no native account home")?;
    if sign_in {
        accounts::clear_signed_out_marker(&home)
            .context("Could not prepare the account's folder")?;
    }
    let executable = resolve_configured(kind).ok_or_else(|| {
        anyhow::anyhow!("{}. {}", kind.not_installed_summary(), kind.install_hint())
    })?;
    let mut command =
        configure_native_profile_terminal(tokio::process::Command::new(executable), kind, &home);
    command.args(args);
    if sign_in {
        command.current_dir(&home);
    }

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
    use super::{logout, parse_values, place_of, remove, rename, set, LOGIN_IN_AGENT_SHELL};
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
            remove(true, selector, false).await,
            remove(true, selector, true).await,
            logout(true, selector).await,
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
        let folder = profile.native_home().unwrap();
        assert!(
            folder.is_dir(),
            "a Claude Code account gets its folder at once"
        );
        remove(false, &profile.selector(), false).await.unwrap();
        assert!(!folder.exists(), "removal deletes the account's folder");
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

    /// A main account is never signed out or removed from the terminal, and nothing runs.
    #[tokio::test]
    async fn a_main_account_is_refused_by_logout_and_remove() {
        for refused in [
            logout(false, "claude_code").await,
            logout(false, "codex").await,
            remove(false, "claude_code", false).await,
        ] {
            let error = refused.unwrap_err().to_string();
            assert!(
                error.contains("It is yours to sign out, in your own terminal")
                    || error.contains("provider@alias"),
                "{error}"
            );
        }
        assert!(LOGIN_IN_AGENT_SHELL.contains("BIOROUTER_TERMINAL"));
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
