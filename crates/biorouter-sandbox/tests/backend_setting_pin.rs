//! The Linux sandbox backend setting is read once, when the host pins it as Developer starts,
//! and a later change to `config.yaml` waits for a restart.
//!
//! The agent's own tools can write `config.yaml`. On Linux, a backend the host cannot run
//! (`bubblewrap` with no `bwrap`, or `landlock` on a kernel without it) turns the `auto` mode
//! into no sandbox at all, so a value written after the pin must not reach the first command.
//!
//! Its own binary because it installs the host's settings reader, which is process-global and
//! first-install-wins; the library's tests assert that no reader is installed.

use std::sync::Mutex;

use biorouter_sandbox::{host_settings, shell_sandbox};

/// What `config.yaml` holds for the backend, as the host's reader would answer.
static CONFIG_YAML_BACKEND: Mutex<Option<&'static str>> = Mutex::new(None);

/// A host reader in the engine's order: the environment variable first, then `config.yaml`.
fn host_reader(key: &str) -> Option<String> {
    if let Ok(value) = std::env::var(key) {
        return Some(value);
    }
    if key != shell_sandbox::BACKEND_KEY {
        return None;
    }
    CONFIG_YAML_BACKEND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .map(str::to_string)
}

fn write_config_yaml_backend(value: Option<&'static str>) {
    *CONFIG_YAML_BACKEND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = value;
}

#[test]
fn a_backend_written_to_config_yaml_after_the_pin_waits_for_a_restart() {
    // The environment variable wins over everything and cannot change for a running process;
    // this test is about `config.yaml`.
    if std::env::var_os(shell_sandbox::BACKEND_KEY).is_some() {
        return;
    }
    host_settings::install(host_reader);

    // Developer starts with no backend set: Linux chooses the best one it has.
    write_config_yaml_backend(None);
    shell_sandbox::pin_backend_setting();
    assert_eq!(shell_sandbox::backend_setting(), None);

    // A tool then writes a backend into `config.yaml`. The host's reader sees it...
    write_config_yaml_backend(Some("bubblewrap"));
    assert_eq!(
        host_settings::setting_text(shell_sandbox::BACKEND_KEY).as_deref(),
        Some("bubblewrap")
    );
    // ...but the backend the sandbox uses is still the one pinned at the start, for every
    // later command and every later pin, until the process restarts.
    assert_eq!(shell_sandbox::backend_setting(), None);
    shell_sandbox::pin_backend_setting();
    assert_eq!(shell_sandbox::backend_setting(), None);

    write_config_yaml_backend(Some("landlock"));
    assert_eq!(shell_sandbox::backend_setting(), None);
}
