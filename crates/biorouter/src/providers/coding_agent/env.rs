//! The subscription-only child environment.
//!
//! Both coding-agent providers drive a vendor CLI that the **user** has already
//! signed in to. The whole point of the feature is that inference is billed to
//! that subscription, not to a metered API key — so the one thing that must
//! never happen is for a stray key in the daemon's environment to silently
//! reroute the run onto an API account.
//!
//! That failure is quiet, which is what makes it dangerous. Claude Code's
//! documented auth precedence has seven levels and `ANTHROPIC_API_KEY` outranks
//! the subscription OAuth token; in `-p` (non-interactive) mode the key is used
//! with no approval prompt. So a machine that merely *has* the variable exported
//! bills the API while the UI still reports "Max". Measured on a dev box: with
//! `ANTHROPIC_API_KEY` set to a bogus value the run reported
//! `apiKeySource: "ANTHROPIC_API_KEY"` and still succeeded — meaning the field
//! alone cannot be trusted as proof of the billing path. Hence *two* defences:
//! remove the possibility here, and assert the observed source at the call site
//! (see each provider's `assert_subscription_auth`).
//!
//! ## Why this is not `prepare_agent_child_command`
//!
//! [`crate::subprocess::prepare_agent_child_command`] strips the **daemon's own**
//! credentials (issue #57) and deliberately keeps everything else, because "the
//! user's environment and an extension's declared credential are not ours to
//! censor". That judgement is right for a shell tool and wrong here: for a
//! subscription-billed CLI the user's *own* `ANTHROPIC_API_KEY` is precisely
//! what has to go. Two different policies, so two different functions. Both are
//! applied, and the ordering matters — see [`configure_subscription_child`].

use std::path::Path;
use tokio::process::Command;

use super::CodingAgentKind;

/// Credentials that would divert a coding-agent CLI off the user's subscription.
///
/// Grouped by what each group reroutes *to*, because the list only makes sense
/// as "every way these two CLIs can be told to bill someone else". Adapted from
/// BioOKF Studio's `subscription_only_environment`, which solved the same problem
/// for the same two binaries.
///
/// This is deliberately **not** "every credential-looking variable". Over-
/// stripping has its own regression history in this repo (issue #24 was a
/// truncated `PATH` breaking every Homebrew binary), and an extension's own
/// credential is none of our business. Everything here is specifically an
/// inference-routing control for `claude` or `codex`.
pub const SUBSCRIPTION_DIVERTING_ENV_KEYS: &[&str] = &[
    // ---- Direct first-party API keys -------------------------------------
    // Claude Code: ANTHROPIC_API_KEY (precedence 3) and ANTHROPIC_AUTH_TOKEN
    // (precedence 2) both outrank the subscription OAuth token (precedence 5).
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    // Codex: an API key here flips `auth_mode` off "chatgpt".
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    // ---- Base-URL redirection -------------------------------------------
    // A rewritten base URL sends subscription-authenticated traffic to a third
    // party. Removing it also removes the header-rewriting proxy trick some
    // harnesses use to disguise themselves, which this provider must not do.
    "ANTHROPIC_BASE_URL",
    "OPENAI_BASE_URL",
    "OPENAI_API_BASE",
    // ---- Claude Code's alternate-backend switches ------------------------
    // Each of these makes Claude Code authenticate to a cloud instead of to
    // claude.ai, so the run is neither subscription-billed nor covered by the
    // consumer terms the user is operating under.
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    // ---- AWS Bedrock ------------------------------------------------------
    "AWS_BEARER_TOKEN_BEDROCK",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_SECURITY_TOKEN",
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    // ---- Google Vertex ----------------------------------------------------
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GCLOUD_PROJECT",
    "CLOUD_ML_REGION",
    // ---- Microsoft Foundry / Azure ---------------------------------------
    "AZURE_OPENAI_API_KEY",
    "AZURE_OPENAI_ENDPOINT",
    "AZURE_CLIENT_ID",
    "AZURE_CLIENT_SECRET",
    "AZURE_TENANT_ID",
    // ---- Claude Code federation and further backends ---------------------
    // Workload identity federation outranks a claude.ai sign-in, and each of
    // the rest moves the run onto another backend or another organisation's
    // billing (research, 2026-12-06).
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_IDENTITY_TOKEN",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "ANTHROPIC_WORKSPACE_ID",
    "ANTHROPIC_SERVICE_ACCOUNT_ID",
    "CLAUDE_CODE_USE_MANTLE",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    // ---- Codex tokens, workload identity and token endpoints ------------
    // `CODEX_ACCESS_TOKEN` outranks `auth.json`; workload identity replaces
    // the stored sign-in; the rest redirect the token endpoints or hand the
    // child another account's token.
    "CODEX_ACCESS_TOKEN",
    "OPENAI_FEDERATION_RULE_ID",
    "OPENAI_IDENTITY_TOKEN_FILE",
    "OPENAI_IDENTITY_TOKEN_SOURCE",
    "OPENAI_SPIFFE_AUDIENCE",
    "OPENAI_SPIFFE_ID",
    "SPIFFE_ENDPOINT_SOCKET",
    "CODEX_GITHUB_PERSONAL_ACCESS_TOKEN",
    "CODEX_CONNECTORS_TOKEN",
    "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
    "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
    "CODEX_APP_SERVER_LOGIN_ISSUER",
    "CODEX_APP_SERVER_CHATGPT_BASE_URL",
];

/// Families of diverting variables named by a prefix and a suffix: every
/// `CLAUDE_CODE_SKIP_*_AUTH` (each skips the sign-in of one backend) and every
/// `CODEX_AGENT_IDENTITY_*` (workload identity). A fixed list cannot name them,
/// so the scrub walks the environment for them.
pub const SUBSCRIPTION_DIVERTING_ENV_FAMILIES: &[(&str, &str)] = &[
    ("CLAUDE_CODE_SKIP_", "_AUTH"),
    ("CODEX_AGENT_IDENTITY_", ""),
];

/// Variables an account's Claude Code child must never inherit: each one
/// outranks the login in the account's folder, or moves the folder that keys
/// its Keychain item (`CLAUDE_SECURESTORAGE_CONFIG_DIR`: set in the daemon's
/// environment, every account would read one item and show one account).
pub const CLAUDE_ACCOUNT_ENV_KEYS: &[&str] = &[
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_PROFILE",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_OAUTH_SCOPES",
    "CLAUDE_CODE_SESSION_ACCESS_TOKEN",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "ANTHROPIC_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
];

/// Variables an account's Codex child must never inherit: `CODEX_SQLITE_HOME`
/// would move this account's state into another folder.
pub const CODEX_ACCOUNT_ENV_KEYS: &[&str] = &["CODEX_SQLITE_HOME"];

/// Whether `name` is a diverting variable, compared with case folded when
/// `fold_case` (Windows, where variable names ignore case). Platform neutral so
/// both comparisons are tested everywhere; [`is_diverting_name`] picks one.
pub fn diverting_name(name: &str, fold_case: bool) -> bool {
    let owned;
    let name = if fold_case {
        owned = name.to_ascii_uppercase();
        owned.as_str()
    } else {
        name
    };
    SUBSCRIPTION_DIVERTING_ENV_KEYS.contains(&name)
        || SUBSCRIPTION_DIVERTING_ENV_FAMILIES
            .iter()
            .any(|(prefix, suffix)| {
                name.len() > prefix.len() + suffix.len()
                    && name.starts_with(prefix)
                    && name.ends_with(suffix)
            })
}

/// [`diverting_name`] as this platform compares variable names.
pub fn is_diverting_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| diverting_name(name, cfg!(windows)))
}

/// Remove every credential that could divert this child off the subscription.
///
/// Returns the same `Command` so it can be chained. This does **not** call
/// [`crate::subprocess::prepare_agent_child_command`]; see
/// [`configure_subscription_child`] for the correct combination and ordering.
pub fn scrub_diverting_credentials(command: &mut Command) -> &mut Command {
    for key in SUBSCRIPTION_DIVERTING_ENV_KEYS {
        command.env_remove(key);
    }
    // The families have no fixed names, so the inherited environment and
    // whatever the caller set on the command are walked for them. On Windows
    // the comparison folds case, so `Codex_Access_Token` goes too.
    let mut walked: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| is_diverting_name(name))
        .collect();
    walked.extend(
        command
            .as_std()
            .get_envs()
            .filter(|(name, value)| value.is_some() && is_diverting_name(name))
            .map(|(name, _)| name.to_os_string()),
    );
    for name in walked {
        command.env_remove(name);
    }
    command
}

/// The one correct way to finish configuring a coding-agent child process.
///
/// ⚠ **Call this LAST**, after every `.env()`, `.envs()`, `.arg()` and
/// `.current_dir()` on the command. Both halves manipulate the same env map that
/// `.env()` writes, so a later `.env()` re-admits what was removed — and for
/// `prepare_agent_child_command` that specifically means re-admitting
/// `BIOROUTER_SERVER__SECRET_KEY`, which would hand a coding agent full
/// authenticated access to the daemon's REST API (issue #57).
///
/// The two scrubs are independent and both are required:
///
/// * [`scrub_diverting_credentials`] — the *user's* inference credentials, so
///   the run stays on the subscription.
/// * `prepare_agent_child_command` — the *daemon's* private credentials, so the
///   child cannot act as the daemon.
pub fn configure_subscription_child(command: &mut Command) -> &mut Command {
    scrub_diverting_credentials(command);
    crate::subprocess::prepare_agent_child_command(command);
    command
}

/// Point a child at one account's own folder, and remove every variable that
/// would let it sign in as another account.
///
/// ⚠ This and [`select_main_codex_throwaway`] are the only places
/// `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are set (`config_dirs_are_set_only_in_env_rs`),
/// so one function decides which folder a child reads.
pub(crate) fn select_native_profile(command: &mut Command, kind: CodingAgentKind, home: &Path) {
    match kind {
        CodingAgentKind::ClaudeCode => {
            command.env("CLAUDE_CONFIG_DIR", home);
            for key in CLAUDE_ACCOUNT_ENV_KEYS {
                command.env_remove(key);
            }
            // A Console or federation profile in `~/.config/anthropic` must not
            // sign in a folder that should read signed out, so the child reads
            // an empty folder inside the account's own.
            command.env("ANTHROPIC_CONFIG_DIR", anthropic_config_dir(home));
        }
        CodingAgentKind::Codex => {
            command.env("CODEX_HOME", home);
            for key in CODEX_ACCOUNT_ENV_KEYS {
                command.env_remove(key);
            }
            command
                .arg("-c")
                .arg(r#"cli_auth_credentials_store="file""#);
        }
    }
}

/// The main Codex account's turn: `CODEX_HOME` names the throwaway folder that
/// links only the person's own `auth.json`. Only ever given a throwaway folder.
pub(crate) fn select_main_codex_throwaway(command: &mut Command, throwaway: &Path) {
    command.env("CODEX_HOME", throwaway);
}

/// `<account folder>/anthropic`, created empty (owner only) when it is missing.
/// A failure to create it still names it, so the child never falls back to the
/// person's own `~/.config/anthropic`.
pub fn anthropic_config_dir(home: &Path) -> std::path::PathBuf {
    let dir = home.join("anthropic");
    if !dir.is_dir() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(error) = builder.create(&dir) {
            tracing::warn!(%error, "could not create the account's Anthropic profile folder");
        }
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key we claim to strip is actually stripped, and nothing else in the
    /// environment is touched. The negative half matters as much as the positive
    /// one: over-stripping is its own regression class in this repo, and an
    /// extension's declared credential is not ours to remove.
    #[test]
    fn strips_every_diverting_credential_and_nothing_else() {
        let mut cmd = Command::new("printenv");
        for key in SUBSCRIPTION_DIVERTING_ENV_KEYS {
            cmd.env(key, "would-divert-billing");
        }
        // Bystanders that must survive: an extension credential, the user's
        // shell, and PATH (issue #24 — a truncated PATH broke every Homebrew
        // binary, so PATH removal is a real regression, not a hypothetical).
        cmd.env("SPOKEAGENT_PASSCODE", "extension-credential")
            .env("PATH", "/usr/bin")
            .env("HOME", "/Users/someone");

        scrub_diverting_credentials(&mut cmd);

        let envs: Vec<(String, Option<String>)> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();

        for key in SUBSCRIPTION_DIVERTING_ENV_KEYS {
            let entry = envs.iter().find(|(k, _)| k == key);
            assert_eq!(
                entry.map(|(_, v)| v.clone()),
                Some(None),
                "{key} must be explicitly removed from the child environment"
            );
        }
        for (name, expected) in [
            ("SPOKEAGENT_PASSCODE", "extension-credential"),
            ("PATH", "/usr/bin"),
            ("HOME", "/Users/someone"),
        ] {
            assert_eq!(
                envs.iter()
                    .find(|(k, _)| k == name)
                    .and_then(|(_, v)| v.clone())
                    .as_deref(),
                Some(expected),
                "{name} is not ours to censor and must survive the scrub"
            );
        }
    }

    /// The two API-key families that actually cause the silent-rebilling bug are
    /// present. Spelled out separately from the loop above so that deleting one
    /// from the list fails a test that names it, rather than passing vacuously.
    #[test]
    fn covers_both_vendors_primary_keys() {
        for required in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "OPENAI_API_KEY",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
        ] {
            assert!(
                SUBSCRIPTION_DIVERTING_ENV_KEYS.contains(&required),
                "{required} must stay in the scrub list"
            );
        }
    }

    /// `configure_subscription_child` removes the daemon secret as well as the
    /// billing-diverting keys. This is the composition test: either scrub alone
    /// leaves a hole, and the ordering doc on the function is only meaningful if
    /// both halves are known to run.
    #[test]
    fn configure_subscription_child_also_drops_the_daemon_secret() {
        let mut cmd = Command::new("printenv");
        cmd.env("BIOROUTER_SERVER__SECRET_KEY", "daemon-private")
            .env("ANTHROPIC_API_KEY", "would-divert-billing")
            .env("PATH", "/usr/bin");

        configure_subscription_child(&mut cmd);

        let envs: Vec<(String, Option<String>)> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for removed in ["BIOROUTER_SERVER__SECRET_KEY", "ANTHROPIC_API_KEY"] {
            assert_eq!(
                envs.iter()
                    .find(|(k, _)| k == removed)
                    .map(|(_, v)| v.clone()),
                Some(None),
                "{removed} must not reach a coding-agent child"
            );
        }
    }

    fn env_map(cmd: &Command) -> Vec<(String, Option<String>)> {
        cmd.as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    fn removed(envs: &[(String, Option<String>)], name: &str) -> bool {
        envs.iter().any(|(k, v)| k == name && v.is_none())
    }

    fn value<'a>(envs: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
        envs.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    /// Every variable the vendor research named (receipts/profiles, 2026-12-06),
    /// each in a scrub list: the common one, a family, or an account's own.
    #[test]
    fn every_researched_variable_is_in_a_scrub_list() {
        let researched = [
            "ANTHROPIC_CUSTOM_HEADERS",
            "ANTHROPIC_PROFILE",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
            "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
            "CLAUDE_CODE_OAUTH_SCOPES",
            "CLAUDE_CODE_SESSION_ACCESS_TOKEN",
            "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
            "ANTHROPIC_API_KEY_FILE_DESCRIPTOR",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            "ANTHROPIC_FEDERATION_RULE_ID",
            "ANTHROPIC_ORGANIZATION_ID",
            "ANTHROPIC_IDENTITY_TOKEN",
            "ANTHROPIC_IDENTITY_TOKEN_FILE",
            "ANTHROPIC_WORKSPACE_ID",
            "ANTHROPIC_SERVICE_ACCOUNT_ID",
            "CLAUDE_CODE_USE_MANTLE",
            "ANTHROPIC_AWS_API_KEY",
            "ANTHROPIC_FOUNDRY_API_KEY",
            "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
            "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
            "CLAUDE_CODE_SKIP_VERTEX_AUTH",
            "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
            "CODEX_SQLITE_HOME",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "OPENAI_BASE_URL",
            "OPENAI_API_BASE",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_FEDERATION_RULE_ID",
            "OPENAI_IDENTITY_TOKEN_FILE",
            "OPENAI_IDENTITY_TOKEN_SOURCE",
            "OPENAI_SPIFFE_AUDIENCE",
            "OPENAI_SPIFFE_ID",
            "SPIFFE_ENDPOINT_SOCKET",
            "CODEX_AGENT_IDENTITY_TOKEN",
            "CODEX_AGENT_IDENTITY_FILE",
            "CODEX_GITHUB_PERSONAL_ACCESS_TOKEN",
            "CODEX_CONNECTORS_TOKEN",
            "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
            "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
            "CODEX_APP_SERVER_LOGIN_ISSUER",
            "CODEX_APP_SERVER_CHATGPT_BASE_URL",
        ];
        for name in researched {
            assert!(
                diverting_name(name, false)
                    || CLAUDE_ACCOUNT_ENV_KEYS.contains(&name)
                    || CODEX_ACCOUNT_ENV_KEYS.contains(&name),
                "{name} is in no scrub list"
            );
        }
    }

    /// The families match by prefix and suffix, and only a whole family name:
    /// the bare prefix, or a name that only starts like one, is not one.
    #[test]
    fn families_match_only_their_own_names() {
        assert!(diverting_name("CLAUDE_CODE_SKIP_BEDROCK_AUTH", false));
        assert!(diverting_name("CODEX_AGENT_IDENTITY_TOKEN", false));
        assert!(!diverting_name("CLAUDE_CODE_SKIP_AUTH", false));
        assert!(!diverting_name("CLAUDE_CODE_SKIP_BEDROCK", false));
        assert!(!diverting_name("CODEX_AGENT_IDENTITY_", false));
        assert!(!diverting_name("CLAUDE_CODE_MAX_OUTPUT_TOKENS", false));
        assert!(!diverting_name("PATH", false));
    }

    /// On Windows variable names ignore case, so the comparison folds it there,
    /// and only there.
    #[test]
    fn windows_comparison_folds_case() {
        for name in [
            "Codex_Access_Token",
            "anthropic_api_key",
            "claude_code_skip_vertex_auth",
            "Codex_Agent_Identity_File",
        ] {
            assert!(diverting_name(name, true), "{name} folded");
            assert!(!diverting_name(name, false), "{name} exact");
        }
    }

    #[cfg(windows)]
    #[test]
    fn this_platform_folds_case() {
        assert!(is_diverting_name(std::ffi::OsStr::new(
            "codex_access_token"
        )));
    }

    #[cfg(not(windows))]
    #[test]
    fn this_platform_compares_exactly() {
        assert!(!is_diverting_name(std::ffi::OsStr::new(
            "codex_access_token"
        )));
        assert!(is_diverting_name(std::ffi::OsStr::new(
            "CODEX_ACCESS_TOKEN"
        )));
    }

    /// A family member set on the command, or inherited from the parent, is
    /// removed; the walk finds both.
    #[test]
    fn family_members_are_removed_from_the_command_and_the_parent() {
        // A name no other test or process uses, so setting it is harmless.
        std::env::set_var("CODEX_AGENT_IDENTITY_SCRUB_TEST_ONLY", "parent");
        let mut cmd = Command::new("printenv");
        cmd.env("CLAUDE_CODE_SKIP_BEDROCK_AUTH", "1")
            .env("PATH", "/usr/bin");
        scrub_diverting_credentials(&mut cmd);
        std::env::remove_var("CODEX_AGENT_IDENTITY_SCRUB_TEST_ONLY");
        let envs = env_map(&cmd);
        assert!(removed(&envs, "CLAUDE_CODE_SKIP_BEDROCK_AUTH"));
        assert!(removed(&envs, "CODEX_AGENT_IDENTITY_SCRUB_TEST_ONLY"));
        assert_eq!(value(&envs, "PATH"), Some("/usr/bin"));
    }

    /// Each new variable, set on the command, is gone from every subscription
    /// child, main or account, Claude Code or Codex.
    #[test]
    fn new_variables_never_reach_any_child() {
        let home = tempfile::tempdir().unwrap();
        for kind in [CodingAgentKind::ClaudeCode, CodingAgentKind::Codex] {
            for account in [false, true] {
                let mut cmd = Command::new("printenv");
                for name in [
                    "ANTHROPIC_FEDERATION_RULE_ID",
                    "CLAUDE_CODE_USE_MANTLE",
                    "CODEX_ACCESS_TOKEN",
                    "SPIFFE_ENDPOINT_SOCKET",
                    "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
                ] {
                    cmd.env(name, "would-divert");
                }
                if account {
                    select_native_profile(&mut cmd, kind, home.path());
                }
                configure_subscription_child(&mut cmd);
                let envs = env_map(&cmd);
                for name in [
                    "ANTHROPIC_FEDERATION_RULE_ID",
                    "CLAUDE_CODE_USE_MANTLE",
                    "CODEX_ACCESS_TOKEN",
                    "SPIFFE_ENDPOINT_SOCKET",
                    "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
                ] {
                    assert!(removed(&envs, name), "{kind:?} account={account}: {name}");
                }
            }
        }
    }

    #[test]
    fn anthropic_config_dir_points_inside_the_account() {
        let home = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("printenv");
        cmd.env("CLAUDE_SECURESTORAGE_CONFIG_DIR", "/elsewhere");
        select_native_profile(&mut cmd, CodingAgentKind::ClaudeCode, home.path());
        configure_subscription_child(&mut cmd);
        let envs = env_map(&cmd);
        let expected = home.path().join("anthropic");
        assert_eq!(
            value(&envs, "ANTHROPIC_CONFIG_DIR"),
            expected.to_str(),
            "the child reads an empty folder inside the account"
        );
        assert!(expected.is_dir(), "the folder is created");
        assert_eq!(std::fs::read_dir(&expected).unwrap().count(), 0);
        assert_eq!(
            value(&envs, "CLAUDE_CONFIG_DIR"),
            home.path().to_str(),
            "the account's own folder"
        );
        assert!(removed(&envs, "CLAUDE_SECURESTORAGE_CONFIG_DIR"));
    }

    #[test]
    fn codex_sqlite_home_is_removed_for_accounts() {
        let home = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("printenv");
        cmd.env("CODEX_SQLITE_HOME", "/elsewhere");
        select_native_profile(&mut cmd, CodingAgentKind::Codex, home.path());
        let envs = env_map(&cmd);
        assert!(removed(&envs, "CODEX_SQLITE_HOME"));
        assert_eq!(value(&envs, "CODEX_HOME"), home.path().to_str());
    }

    /// The main account's child is never given an account variable.
    #[test]
    fn the_main_codex_child_gets_only_its_throwaway() {
        let throwaway = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("printenv");
        select_main_codex_throwaway(&mut cmd, throwaway.path());
        configure_subscription_child(&mut cmd);
        let envs = env_map(&cmd);
        assert_eq!(value(&envs, "CODEX_HOME"), throwaway.path().to_str());
        assert!(value(&envs, "CLAUDE_CONFIG_DIR").is_none());
        assert!(value(&envs, "ANTHROPIC_CONFIG_DIR").is_none());
    }

    /// Two accounts' children each name only their own folder.
    #[test]
    fn two_accounts_children_name_only_their_own_folder() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for kind in [CodingAgentKind::ClaudeCode, CodingAgentKind::Codex] {
            let mut first = Command::new("printenv");
            let mut second = Command::new("printenv");
            select_native_profile(&mut first, kind, a.path());
            select_native_profile(&mut second, kind, b.path());
            for (cmd, own, other) in [(&first, &a, &b), (&second, &b, &a)] {
                let envs = env_map(cmd);
                let other = other.path().to_string_lossy().into_owned();
                assert!(
                    envs.iter()
                        .filter_map(|(_, v)| v.as_deref())
                        .all(|v| !v.starts_with(&other)),
                    "{kind:?} child names another account's folder"
                );
                let var = match kind {
                    CodingAgentKind::ClaudeCode => "CLAUDE_CONFIG_DIR",
                    CodingAgentKind::Codex => "CODEX_HOME",
                };
                assert_eq!(value(&envs, var), own.path().to_str());
            }
        }
    }

    /// `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are set in this file only, so one
    /// place decides which folder a child reads.
    #[test]
    fn config_dirs_are_set_only_in_env_rs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs")
                    || path.ends_with("providers/coding_agent/env.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                for var in ["CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
                    if compact.contains(&format!(".env(\"{var}\"")) {
                        offenders.push(format!("{} sets {var}", path.display()));
                    }
                }
            }
        }
        assert!(offenders.is_empty(), "{offenders:#?}");
    }
}
