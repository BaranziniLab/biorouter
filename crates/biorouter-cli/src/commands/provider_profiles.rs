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
use biorouter::providers::setup_fields::FieldPlace;
use biorouter::providers::provider_profiles::{
    delete_profile, get_profile, list_profiles, parse_profile_selector, profile_config_keys,
    provision_native_home, save_profile, ProfileError, ProviderProfile,
};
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
        #[arg(value_name = "PROVIDER@ALIAS")]
        selector: String,
        /// Read an object of configuration key/value strings from stdin
        #[arg(long)]
        stdin: bool,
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
        ProfileCommand::Set { selector, stdin } => set(&selector, stdin).await,
        ProfileCommand::Remove { selector } => remove(&selector),
        ProfileCommand::Login { selector } => login(&selector),
        ProfileCommand::Exec { selector, args } => exec(&selector, args),
    }
}

#[derive(Serialize)]
struct ProfileSummary {
    selector: String,
    provider: String,
    alias: String,
    is_default: bool,
}

fn list(format: TextOrJson) -> Result<()> {
    let default = Config::global().get_biorouter_provider().ok();
    let summaries: Vec<_> = list_profiles()?
        .into_iter()
        .map(|profile| {
            let selector = profile.selector();
            ProfileSummary {
                is_default: default.as_deref() == Some(&selector),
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
            let suffix = if profile.is_default { " (default)" } else { "" };
            print_line(format!("{}{suffix}", profile.selector));
        }
    }
    Ok(())
}

async fn set(selector: &str, stdin: bool) -> Result<()> {
    let (provider, alias) =
        parse_profile_selector(selector)?.ok_or(ProfileError::InvalidSelector)?;
    let metadata = provider_profile_metadata(provider).await?;
    let keys = profile_config_keys(provider, &metadata.config_keys);

    let values = if keys.is_empty() && !stdin {
        BTreeMap::new()
    } else {
        needs_terminal::require(
            !needs_terminal::in_agent_shell(),
            "Enter account profile credentials yourself in a terminal on this computer.",
        )?;
        if stdin {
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
            let existing = match get_profile(selector) {
                Ok(profile) => Some(profile),
                Err(ProfileError::NotFound) => None,
                Err(error) => return Err(error.into()),
            };
            prompt_values(selector, &keys, existing.as_ref())?
        }
    };
    let profile = save_profile(provider, alias, &keys, values)?;
    print_line(format!("Saved {}.", profile.selector()));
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
    key.place.unwrap_or(if key.required && key.default.is_none() {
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

fn remove(selector: &str) -> Result<()> {
    match delete_profile(selector) {
        Err(ProfileError::InUse) => {
            bail!("Choose a different default or worker provider before removing {selector}.");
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
    use super::{parse_values, place_of};
    use biorouter::providers::base::ConfigKey;
    use biorouter::providers::setup_fields::FieldPlace;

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
