//! First-request budget, command-line rosters: the first request `biorouter run` sends to its model,
//! for the default roster, with Code Execution off, and with the small-local prompt variant.
//!
//! Each run is the real binary in a fresh root, from a cleared environment, against a fake model on
//! loopback (`budget_support::FakeModel`). The counts are compared with
//! `crates/biorouter/tests/budget/first-request-ceilings.json` (see `budget_support`).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[path = "../../biorouter/tests/budget_support/mod.rs"]
mod budget_support;

use std::time::Duration;

use budget_support::{FakeModel, FirstRequest, Scrub, FIRST_MESSAGE, PASSED_THROUGH};

/// Code Execution turned off, everything else the defaults.
const CODE_EXECUTION_OFF: &str = "extensions:\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: ''\n    bundled: true\n    available_tools: []\n";

async fn first_request(
    config_yaml: Option<&str>,
    extra_env: &[(&str, &str)],
) -> (FirstRequest, Scrub) {
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let root = scratch.path().join("root");
    let work = scratch.path().join("work");
    for path in [&home, &root.join("config"), &root.join("data"), &work] {
        std::fs::create_dir_all(path).unwrap();
    }
    if let Some(yaml) = config_yaml {
        std::fs::write(root.join("config").join("config.yaml"), yaml).unwrap();
    }
    let model = FakeModel::start().await;
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouter"));
    command
        .args(["run", "--no-session", "--text", FIRST_MESSAGE])
        .env_clear()
        .envs(budget_support::home_environment(&home))
        .env("BIOROUTER_PATH_ROOT", &root)
        .env("BIOROUTER_PROVIDER", "openai")
        .env("BIOROUTER_MODEL", "gpt-4o")
        .env("OPENAI_HOST", &model.endpoint)
        .env("OPENAI_BASE_PATH", "v1/chat/completions")
        .env("OPENAI_API_KEY", "synthetic-loopback-budget-key")
        // Biorouter Copilot cannot work from a folder that does not exist, on every OS alike.
        .env("BIOROUTER_COMPUTER_USE_DIR", scratch.path().join("missing"))
        .env("TOKIO_WORKER_THREADS", "2")
        .env("DO_NOT_TRACK", "1")
        .current_dir(&work)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    for key in PASSED_THROUGH {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let output = tokio::time::timeout(Duration::from_secs(180), command.output())
        .await
        .expect("biorouter run did not finish within three minutes")
        .unwrap();
    let turn = model.first_turn();
    model.stop().await;
    assert!(
        output.status.success(),
        "biorouter run failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let turn = turn.expect("the chat's first turn never reached the fake model");
    let request = FirstRequest::from_chat_completions(&turn).unwrap();
    let scrub = Scrub::new()
        .path(scratch.path(), "<root>")
        .path(&root, "<root>");
    // The scratch folder is removed when `scratch` drops; the scrub keeps its spellings.
    drop(scratch);
    (request, scrub)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_request_of_the_default_command_line_roster_fits_its_ceilings() {
    let (request, scrub) = first_request(None, &[]).await;
    budget_support::check("cli-default", &scrub.request(&request)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_request_with_code_execution_off_fits_its_ceilings() {
    let (request, scrub) = first_request(Some(CODE_EXECUTION_OFF), &[]).await;
    budget_support::check("cli-code-execution-off", &scrub.request(&request)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_request_of_the_small_local_variant_fits_its_ceilings() {
    let (request, scrub) =
        first_request(None, &[("BIOROUTER_SYSTEM_PROMPT_VARIANT", "small_local")]).await;
    budget_support::check("cli-small-local", &scrub.request(&request)).await;
}
