//! **Live**: Claude Code's model list, read from the real, signed-in CLI.
//!
//! `provider_model_refresh_claude_code` replays recorded answers through a fake
//! `claude`. This file asks the installed CLI itself, which is the only way to
//! learn that a new release still answers `initialize` with its models.
//!
//! ⚠ `#[ignore]`d: it starts the person's own CLI and needs it signed in to a
//! Claude subscription. A listing sends no prompt and costs no usage. Run it
//! deliberately, and with `CLAUDE_CODE_COMMAND` to try another install:
//!
//! ```text
//! cargo test -p biorouter --test claude_code_model_list_live -- --ignored --test-threads=1
//! ```
//!
//! The catalog's disk copy goes to a temporary folder, never to the person's
//! own state folder.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use biorouter::model::ModelConfig;
use biorouter::providers::base::Provider;
use biorouter::providers::claude_code::{ClaudeCodeProvider, CLAUDE_CODE_DEFAULT_MODEL};
use biorouter::providers::coding_agent::catalog::CatalogSource;

#[tokio::test]
#[ignore = "starts the person's own signed-in `claude`; run deliberately"]
async fn the_installed_claude_lists_opus_5_5_first() {
    let state = tempfile::tempdir().unwrap();
    let _env = env_lock::lock_env([("BIOROUTER_PATH_ROOT", state.path().to_str())]);
    let provider =
        ClaudeCodeProvider::from_env(ModelConfig::new(CLAUDE_CODE_DEFAULT_MODEL).unwrap())
            .await
            .expect("the `claude` CLI must be installed");

    let read = provider
        .model_catalogue()
        .await
        .expect("a signed-in subscription")
        .expect("Claude Code reads a live list");
    for model in &read.models {
        println!(
            "{} {:?} aliases={:?} default={} efforts={:?}",
            model.id, model.display_name, model.aliases, model.cli_default, model.efforts
        );
    }
    println!("version: {:?}", read.version_line);

    assert_eq!(
        read.source,
        CatalogSource::Live,
        "the CLI did not answer ({:?}); is it signed in?",
        read.reason
    );
    assert_eq!(read.signed_in, Some(true));
    assert_eq!(
        read.ids().first().map(String::as_str),
        Some(CLAUDE_CODE_DEFAULT_MODEL)
    );
    assert!(read.models.len() >= 4, "{:?}", read.ids());
    for model in &read.models {
        assert!(
            !model.id.contains('['),
            "{} is a CLI value, not a resolved id",
            model.id
        );
    }
}
