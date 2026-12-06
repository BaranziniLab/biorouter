//! **Live**: Claude Code's model list and context windows, read from the real,
//! signed-in CLI.
//!
//! `provider_model_refresh_claude_code` replays recorded answers through a fake
//! `claude`. This file asks the installed CLI itself, which is the only way to
//! learn that a new release still answers `initialize` with its models, and
//! the only way to learn the window a model really runs at: the CLI's model
//! list carries no window.
//!
//! Three live tests, each `#[ignore]`d because it starts the person's own CLI
//! and needs it signed in to a Claude subscription:
//!
//! * `the_installed_claude_lists_opus_5_5_first`: one listing, no prompt, no
//!   usage.
//! * `the_cli_states_the_window_biorouter_uses_for_each_listed_model`: for
//!   every listed id, the CLI's own `get_context_usage` answer (the window it
//!   compacts at), again with no prompt and no usage. BioRouter's window may
//!   never be larger than the CLI's, and for the default model it must be
//!   equal.
//! * `one_turn_reports_the_window_of_the_default_model`: **one real turn**,
//!   billed to the signed-in plan, through BioRouter's own turn path, reading
//!   the `modelUsage.contextWindow` the CLI reports in the turn's result. This
//!   is decision 3's measurement. `BIOROUTER_LIVE_CLAUDE_TURN_MODELS` (ids
//!   separated by commas) replaces the default model with others; each is a
//!   real turn, and a Fable turn can bill usage credits under `-p` without
//!   asking, so add Fable only deliberately. A turn the account refuses (a
//!   usage limit) fails the test with the CLI's own refusal: nothing was
//!   measured.
//!
//! ```text
//! env -u CLAUDECODE -u CLAUDE_CODE_ENTRYPOINT \
//!   cargo test -p biorouter --test claude_code_model_list_live -- --ignored --test-threads=1
//! ```
//!
//! `CLAUDE_CODE_COMMAND` points them at another install. The catalog's disk
//! copy goes to a temporary folder, never to the person's own state folder.
//!
//! The parsing the live tests measure with is tested offline here too, against
//! answers the CLI gave on 2026-12-06, so a live run that fails is a fact
//! about the CLI and not about this file.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use serde_json::Value;

/// The window the CLI states for its model in a `get_context_usage` answer:
/// `rawMaxTokens`, the window before any compaction setting, else
/// `maxTokens`. `None` when neither is a positive number.
fn stated_window(body: &Value) -> Option<u64> {
    ["rawMaxTokens", "maxTokens"]
        .iter()
        .find_map(|key| body.get(*key).and_then(Value::as_u64))
        .filter(|window| *window > 0)
}

/// The window the CLI reported for `model` in the `result` frame of a turn,
/// read from its stdout. A refused turn, or one whose `modelUsage` names no
/// entry for the model, is an error that says what came back: nothing was
/// measured.
///
/// The entry is the one keyed by `model`, else the one key that starts with it
/// (a dated id), else the only entry. Several entries none of which is the
/// model's are an error, because a helper model's window is not the turn's.
fn turn_window(stdout: &str, model: &str) -> Result<u64, String> {
    let result = stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|frame| frame.get("type").and_then(Value::as_str) == Some("result"))
        .ok_or_else(|| "the CLI wrote no result frame".to_string())?;
    if result.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "the turn was refused ({}): {}",
            result
                .get("api_error_status")
                .map(Value::to_string)
                .unwrap_or_else(|| "no status".into()),
            result.get("result").and_then(Value::as_str).unwrap_or("")
        ));
    }
    let usage = result
        .get("modelUsage")
        .and_then(Value::as_object)
        .ok_or_else(|| "the result frame has no modelUsage".to_string())?;
    let entry = usage
        .get(model)
        .or_else(|| {
            let mut dated = usage.iter().filter(|(key, _)| key.starts_with(model));
            match (dated.next(), dated.next()) {
                (Some((_, entry)), None) => Some(entry),
                _ => None,
            }
        })
        .or_else(|| {
            if usage.len() == 1 {
                usage.values().next()
            } else {
                None
            }
        })
        .ok_or_else(|| {
            format!(
                "modelUsage has no entry for {model}: {:?}",
                usage.keys().collect::<Vec<_>>()
            )
        })?;
    entry
        .get("contextWindow")
        .and_then(Value::as_u64)
        .filter(|window| *window > 0)
        .ok_or_else(|| format!("{model}'s modelUsage entry has no contextWindow: {entry}"))
}

/// What `claude` 2.1.337 answered to `get_context_usage` for
/// `--model claude-opus-5-5` on 2026-12-06 (signed in, no prompt), cut to the
/// fields this file reads plus two it does not.
const STATED_OPUS: &str = r#"{"totalTokens":9,"maxTokens":1000000,"rawMaxTokens":1000000,
"autocompactSource":"model-default","percentage":0,"autoCompactThreshold":967000,
"isAutoCompactEnabled":true,"model":"claude-opus-5-5"}"#;

/// The result frame of the one turn tried on 2026-12-06 with `claude` 2.1.337
/// on `claude-opus-5-5`, cut to the fields `turn_window` reads: the account's
/// weekly limit refused it, so its `modelUsage` is empty.
const REFUSED_TURN: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"result":"You've hit your weekly limit","modelUsage":{}}"#;

#[test]
fn a_stated_window_is_read_from_raw_max_tokens() {
    let body: Value = serde_json::from_str(STATED_OPUS).unwrap();
    assert_eq!(stated_window(&body), Some(1_000_000));
    assert_eq!(
        stated_window(&serde_json::json!({"maxTokens": 200000})),
        Some(200_000)
    );
    assert_eq!(
        stated_window(&serde_json::json!({"rawMaxTokens": 0, "maxTokens": 0})),
        None
    );
    assert_eq!(stated_window(&serde_json::json!({})), None);
}

#[test]
fn a_refused_turn_measures_nothing_and_says_why() {
    let stdout = format!("{{\"type\":\"system\",\"subtype\":\"init\"}}\n{REFUSED_TURN}\n");
    let error = turn_window(&stdout, "claude-opus-5-5").unwrap_err();
    assert!(error.contains("refused (429)"), "{error}");
    assert!(error.contains("weekly limit"), "{error}");
    assert_eq!(
        turn_window("", "claude-opus-5-5").unwrap_err(),
        "the CLI wrote no result frame"
    );
}

/// The shape follows the CLI's own `modelUsage` schema (per model:
/// `inputTokens`, `outputTokens`, the cache counts, `webSearchRequests`,
/// `costUSD`, `contextWindow`, `maxOutputTokens`); no measured turn on a
/// current model could be captured, so the numbers are made up.
#[test]
fn a_turn_reports_the_window_of_the_model_it_ran() {
    let usage = |window: u64| {
        serde_json::json!({"inputTokens": 3, "outputTokens": 2, "cacheReadInputTokens": 0,
            "cacheCreationInputTokens": 0, "webSearchRequests": 0, "costUSD": 0.0,
            "contextWindow": window, "maxOutputTokens": 128000})
    };
    let frame = |model_usage: Value| {
        serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
            "result": "ok", "modelUsage": model_usage})
        .to_string()
    };

    let two = frame(serde_json::json!({
        "claude-haiku-5-5": usage(1_000_000),
        "claude-fable-5-2": usage(200_000),
    }));
    assert_eq!(turn_window(&two, "claude-fable-5-2"), Ok(200_000));
    assert_eq!(turn_window(&two, "claude-haiku-5-5"), Ok(1_000_000));
    assert!(turn_window(&two, "claude-opus-5-5")
        .unwrap_err()
        .contains("no entry for claude-opus-5-5"));

    let dated = frame(serde_json::json!({
        "claude-opus-5-5-20261117": usage(1_000_000),
        "claude-haiku-5-5": usage(1_000_000),
    }));
    assert_eq!(turn_window(&dated, "claude-opus-5-5"), Ok(1_000_000));

    let only = frame(serde_json::json!({"claude-opus-5-5[1m]": usage(1_000_000)}));
    assert_eq!(turn_window(&only, "claude-opus-5-5"), Ok(1_000_000));

    let no_window = frame(serde_json::json!({"claude-opus-5-5": {"inputTokens": 3}}));
    assert!(turn_window(&no_window, "claude-opus-5-5")
        .unwrap_err()
        .contains("no contextWindow"));
}

#[cfg(unix)]
mod live {
    use super::{stated_window, turn_window};
    use biorouter::agents::effort::ReasoningEffort;
    use biorouter::conversation::message::Message;
    use biorouter::model::ModelConfig;
    use biorouter::providers::base::Provider;
    use biorouter::providers::claude_code::{
        claude_code_context_window, ClaudeCodeProvider, CLAUDE_CODE_DEFAULT_MODEL,
    };
    use biorouter::providers::coding_agent::catalog::CatalogSource;
    use biorouter::providers::coding_agent::discovery;
    use biorouter::providers::coding_agent::env::configure_subscription_child;
    use biorouter::providers::coding_agent::CodingAgentKind;
    use serde_json::{json, Value};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
    use tokio::process::{ChildStdin, ChildStdout};

    /// The CLI a chat would start: `CLAUDE_CODE_COMMAND`, else discovery.
    fn installed_claude() -> PathBuf {
        discovery::resolve_configured(CodingAgentKind::ClaudeCode)
            .expect("the `claude` CLI must be installed")
    }

    /// The window a chat on `model` is sized at: what `get_model_config`
    /// returns for it, the value compaction and the gauge read.
    async fn biorouter_window(model: &str) -> usize {
        let provider = ClaudeCodeProvider::from_env(ModelConfig::new(model).unwrap())
            .await
            .expect("the `claude` CLI must be installed");
        let window = provider
            .get_model_config()
            .context_limit
            .expect("Claude Code always states a window");
        assert_eq!(window, claude_code_context_window(model), "{model}");
        window
    }

    /// Write one control request and wait at most 30 s for the response with
    /// its id; every other line is skipped.
    async fn control(
        stdin: &mut ChildStdin,
        lines: &mut Lines<BufReader<ChildStdout>>,
        request_id: &str,
        request: Value,
    ) -> Value {
        let line = json!({"type": "control_request", "request_id": request_id, "request": request});
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
        let read = async {
            while let Some(line) = lines.next_line().await.unwrap() {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if frame["type"] == "control_response"
                    && frame["response"]["request_id"] == request_id
                {
                    return frame["response"].clone();
                }
            }
            panic!("claude closed its output before answering {request_id}");
        };
        tokio::time::timeout(Duration::from_secs(30), read)
            .await
            .unwrap_or_else(|_| panic!("claude did not answer {request_id} in 30 s"))
    }

    /// The CLI's `get_context_usage` answer for `model`: started with a turn's
    /// isolation flags and `--model`, sent `initialize` and then the request,
    /// never a prompt. Returns the stated window and the model the CLI says
    /// it resolved.
    async fn ask_stated_window(command: &Path, model: &str) -> (u64, Option<String>) {
        let cwd = tempfile::tempdir().unwrap();
        let mut cmd = tokio::process::Command::new(command);
        cmd.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--tools",
            "",
            "--no-session-persistence",
            "--model",
            model,
        ])
        .current_dir(cwd.path())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
        configure_subscription_child(&mut cmd);
        let mut child = cmd.spawn().expect("start claude");
        let mut stdin = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

        let init = control(
            &mut stdin,
            &mut lines,
            "window-init",
            json!({"subtype": "initialize"}),
        )
        .await;
        assert_eq!(init["subtype"], "success", "initialize was refused: {init}");
        let usage = control(
            &mut stdin,
            &mut lines,
            "window-usage",
            json!({"subtype": "get_context_usage", "detail": "summary"}),
        )
        .await;
        assert_eq!(
            usage["subtype"], "success",
            "get_context_usage was refused: {usage}"
        );
        drop(stdin);
        let _ = child.kill().await;
        let body = &usage["response"];
        let window = stated_window(body).unwrap_or_else(|| panic!("no window in {body}"));
        (window, body["model"].as_str().map(str::to_string))
    }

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

    /// No prompt, no usage: the CLI's stated window for every id it lists.
    /// BioRouter may size a model below what the CLI states (Fable is held at
    /// 200,000 until a turn measures it) but never above, and for the default
    /// model the two must agree.
    #[tokio::test]
    #[ignore = "starts the person's own signed-in `claude`; run deliberately"]
    async fn the_cli_states_the_window_biorouter_uses_for_each_listed_model() {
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
        assert_eq!(read.source, CatalogSource::Live, "{:?}", read.reason);

        let command = installed_claude();
        let mut over = Vec::new();
        for id in read.ids() {
            let (stated, resolved) = ask_stated_window(&command, &id).await;
            let ours = biorouter_window(&id).await;
            println!(
                "{id}: the CLI states {stated} (resolved {resolved:?}), BioRouter uses {ours}"
            );
            assert_eq!(resolved.as_deref(), Some(id.as_str()), "{id}");
            if ours as u64 > stated {
                over.push(format!("{id}: BioRouter {ours}, the CLI {stated}"));
            }
            if id == CLAUDE_CODE_DEFAULT_MODEL {
                assert_eq!(ours as u64, stated, "the default model's window");
            }
        }
        assert!(
            over.is_empty(),
            "BioRouter sizes these above the CLI's own window, so compaction would \
             come too late; lower their CLAUDE_CODE_WINDOWS entries:\n{}",
            over.join("\n")
        );
    }

    /// The models the turn test runs: `BIOROUTER_LIVE_CLAUDE_TURN_MODELS`, else
    /// the default model alone.
    fn turn_models() -> Vec<String> {
        match std::env::var("BIOROUTER_LIVE_CLAUDE_TURN_MODELS") {
            Ok(list) if !list.trim().is_empty() => list
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect(),
            _ => vec![CLAUDE_CODE_DEFAULT_MODEL.to_string()],
        }
    }

    /// One real turn on `model` through BioRouter's own turn path (the
    /// provider's arguments, environment scrub and stdin prompt), with the
    /// CLI's stdout copied to a file by a wrapper, so the result frame the
    /// provider reads is the one measured here.
    async fn measure_one_turn(real: &Path, model: &str) -> Result<u64, String> {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("stdout.ndjson");
        let wrapper = dir.path().join("claude");
        let quote =
            |path: &Path| format!("'{}'", path.display().to_string().replace('\'', r"'\''"));
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/bash\nset -o pipefail\n{} \"$@\" | /usr/bin/tee -a {}\n",
                quote(real),
                quote(&out)
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let config = ModelConfig::new(model)
            .unwrap()
            .with_reasoning_effort(Some(ReasoningEffort::Quick));
        let outcome = ClaudeCodeProvider::for_tests(wrapper, model)
            .complete_with_model(
                &config,
                "Answer with the single word ok.",
                &[Message::user().with_text("Say ok.")],
                &[],
            )
            .await;
        let stdout = std::fs::read_to_string(&out).unwrap_or_default();
        turn_window(&stdout, model).map_err(|error| format!("{error} (provider: {outcome:?})"))
    }

    /// Decision 3's measurement: one real turn per model, and the window the
    /// CLI reports for it in `modelUsage` must be the window BioRouter sizes
    /// the chat at.
    #[tokio::test]
    #[ignore = "runs one real turn per model on the person's own subscription"]
    async fn one_turn_reports_the_window_of_the_default_model() {
        let state = tempfile::tempdir().unwrap();
        let _env = env_lock::lock_env([("BIOROUTER_PATH_ROOT", state.path().to_str())]);
        let real = installed_claude();
        let mut wrong = Vec::new();
        for model in turn_models() {
            let measured = measure_one_turn(&real, &model)
                .await
                .unwrap_or_else(|error| panic!("{model}: nothing was measured: {error}"));
            let ours = biorouter_window(&model).await;
            println!("{model}: the turn reported {measured}, BioRouter uses {ours}");
            if measured != ours as u64 {
                wrong.push(format!(
                    "{model}: a turn ran at {measured}, BioRouter uses {ours}"
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "set these models' CLAUDE_CODE_WINDOWS entries (claude_code.rs) to the \
             measured window, or remove an entry the registry already matches:\n{}",
            wrong.join("\n")
        );
    }
}
