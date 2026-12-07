//! L13: model checks against the real providers, with real keys. Ignored: run
//! it by hand.
//!
//! ```bash
//! set -a; source /Users/wgu/Desktop/BioRouter/live-test.env; set +a
//! BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --test models_checks_live -- --ignored --test-threads=1
//! ```
//!
//! Keys come from environment variables only and are written into this
//! binary's throwaway configuration through the core writer, as a setup card
//! would. The test takes each variable out of its environment before anything
//! runs, because the configuration reads an environment variable before its
//! own files: a real key left there would answer for the corrupted copy. Each check must pass Built, Credentials and Reply; the Tool call
//! outcome is recorded. A corrupted copy of each key must fail at Credentials
//! with its fix sentence. Every result is searched for the environment values
//! without printing them. A provider whose variables are absent is skipped
//! with a line saying so.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::collections::HashMap;
use std::sync::Arc;

use biorouter::config::Config;
use biorouter::model_setup::checks::{CheckJobs, LiveChecker, ModelCheck, Outcome};
use biorouter::model_setup::store::Store;
use biorouter::model_setup::CheckTarget;

struct Case {
    target: CheckTarget,
    secrets: &'static [&'static str],
    params: &'static [&'static str],
    /// The secret to corrupt for the rejected-key run.
    corrupt: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            target: CheckTarget::chat("versa_azure", None),
            secrets: &["VERSA_AZURE_API_KEY"],
            params: &["VERSA_AZURE_ENDPOINT", "VERSA_AZURE_API_VERSION"],
            corrupt: "VERSA_AZURE_API_KEY",
        },
        Case {
            target: CheckTarget::chat("versa_bedrock", None),
            secrets: &[
                "VERSA_BEDROCK_ACCESS_KEY_ID",
                "VERSA_BEDROCK_SECRET_ACCESS_KEY",
            ],
            params: &["VERSA_BEDROCK_REGION"],
            corrupt: "VERSA_BEDROCK_SECRET_ACCESS_KEY",
        },
        Case {
            target: CheckTarget::chat("baseten", None),
            secrets: &["BASETEN_API_KEY"],
            params: &[],
            corrupt: "BASETEN_API_KEY",
        },
        Case {
            target: CheckTarget::decision("baseten_decision", "joey-1"),
            secrets: &["BASETEN_API_KEY"],
            params: &[],
            corrupt: "BASETEN_API_KEY",
        },
    ]
}

/// Every variable the cases read, taken out of the environment.
type Values = HashMap<&'static str, String>;

fn take_values() -> Values {
    let mut values = Values::new();
    for case in cases() {
        for name in case.secrets.iter().chain(case.params) {
            if let Ok(value) = std::env::var(name) {
                if !value.trim().is_empty() {
                    values.insert(*name, value);
                }
            }
            std::env::remove_var(name);
        }
    }
    values
}

fn present(case: &Case, values: &Values) -> bool {
    case.secrets.iter().all(|name| values.contains_key(name))
}

/// The same characters, reordered, so the provider rejects it and it is still
/// shaped like a key.
fn corrupted(value: &str) -> String {
    value.chars().rev().collect()
}

fn write_keys(case: &Case, values: &Values, corrupt: bool) {
    let config = Config::global();
    for name in case.secrets {
        let value = values[name].clone();
        let value = if corrupt && *name == case.corrupt {
            corrupted(&value)
        } else {
            value
        };
        config.set_secret(name, &value).unwrap();
    }
    for name in case.params {
        if let Some(value) = values.get(name) {
            config.set_param(name, value.clone()).unwrap();
        }
    }
}

fn assert_holds_no_value(check: &ModelCheck, case: &Case, values: &Values) {
    let text = serde_json::to_string(check).unwrap();
    for name in case.secrets {
        let value = &values[name];
        assert!(
            !text.contains(value.as_str()) && !text.contains(&corrupted(value)),
            "{}: a result holds the value of {name}",
            case.target.id()
        );
    }
}

async fn run(jobs: &Arc<CheckJobs>, target: &CheckTarget) -> ModelCheck {
    let id = jobs.start(vec![target.clone()], None);
    let view = jobs.wait(&id).await.expect("the job");
    view.targets[0]
        .result
        .clone()
        .unwrap_or_else(|| panic!("{}: no result", target.id()))
}

fn step(check: &ModelCheck, name: &str) -> Option<Outcome> {
    check
        .steps
        .iter()
        .find(|step| step.name == name)
        .map(|step| step.outcome)
}

#[test]
#[ignore = "sends real requests with keys from live-test.env"]
fn real_keys_pass_and_corrupted_keys_fail_at_credentials() {
    // Before any thread starts: see the module comment.
    let values = take_values();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check_every_case(values));
}

async fn check_every_case(values: Values) {
    let store = tempfile::tempdir().unwrap();
    let jobs = CheckJobs::new(Arc::new(LiveChecker), Store::at(store.path()));
    let mut ran = 0;
    for case in cases() {
        let id = case.target.id();
        if !present(&case, &values) {
            println!("{id}: skipped, its variables are not set");
            continue;
        }
        ran += 1;
        write_keys(&case, &values, false);
        let check = run(&jobs, &case.target).await;
        assert_holds_no_value(&check, &case, &values);
        let names: Vec<&str> = check.steps.iter().map(|step| step.name.as_str()).collect();
        println!("{id}: {:?} {names:?}", check.outcome);
        if case.target.kind == biorouter::model_setup::TargetKind::Decision {
            assert_eq!(
                step(&check, "Decide"),
                Some(Outcome::Passed),
                "{id}: {check:?}"
            );
        } else {
            for name in ["Built", "Credentials", "Reply"] {
                assert_eq!(
                    step(&check, name),
                    Some(Outcome::Passed),
                    "{id} {name}: {check:?}"
                );
            }
            println!("{id}: Tool call {:?}", step(&check, "Tool call"));
        }

        write_keys(&case, &values, true);
        let check = run(&jobs, &case.target).await;
        assert_holds_no_value(&check, &case, &values);
        assert_eq!(check.outcome, Outcome::Failed, "{id}: {check:?}");
        if case.target.kind != biorouter::model_setup::TargetKind::Decision {
            assert_eq!(
                step(&check, "Credentials"),
                Some(Outcome::Failed),
                "{id}: {check:?}"
            );
        }
        assert!(
            check
                .fix
                .as_deref()
                .is_some_and(|fix| fix.contains("did not accept the key")),
            "{id}: {:?}",
            check.fix
        );
        write_keys(&case, &values, false);
    }
    println!("{ran} providers checked");
}
