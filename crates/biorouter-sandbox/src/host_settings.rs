//! The settings this crate and the developer server read, resolved by the process that hosts
//! them.
//!
//! The shell sandbox's mode, backend and network switch, the foreground shell timeout and the
//! developer's undo history were read only from the environment. They are settings in
//! `config.yaml` now, and `config.yaml` belongs to the engine crate, which depends on this one
//! and not the other way round. So the engine hands this crate a reader
//! (`biorouter::config::install_sandbox_settings`, which asks
//! `Config::get_param_text`): the environment variable first, exactly as before, then the
//! value in `config.yaml`.
//!
//! Until a reader is installed, [`setting_text`] reads the environment alone, which is what
//! every caller did before. A process that runs the developer server installs it before the
//! server starts, so a value set in `config.yaml` is never ignored there.

use std::sync::OnceLock;

/// The reader the host process installed.
static READER: OnceLock<fn(&str) -> Option<String>> = OnceLock::new();

/// Install the host's reader. The first install wins; later calls change nothing, so every
/// door that may start the developer server can call it.
pub fn install(reader: fn(&str) -> Option<String>) {
    let _ = READER.set(reader);
}

/// Whether a host reader is installed.
pub fn installed() -> bool {
    READER.get().is_some()
}

/// The raw text of setting `key`, for its reader to parse: the host's answer when a reader is
/// installed, else the environment variable, or `None` when neither holds it.
pub fn setting_text(key: &str) -> Option<String> {
    match READER.get() {
        Some(read) => read(key),
        None => std::env::var(key).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing in this crate's tests installs a reader, so a setting reads as its environment
    /// variable, which is what every caller read before the host could hand one in.
    #[test]
    fn without_a_reader_a_setting_is_its_environment_variable() {
        assert!(!installed());
        assert_eq!(setting_text("PATH"), std::env::var("PATH").ok());
        assert_eq!(setting_text("BIOROUTER_SANDBOX_TEST_NEVER_SET"), None);
    }
}
