biorouter::keep_this_test_binary_off_the_os_credential_store!();

// Claude Code's model list, read from a fake `claude` that answers the
// stream-json control requests from the recorded fixtures under
// `tests/fixtures/coding_agent/claude/`.

use std::path::Path;

/// The fixture files that hold a CLI's model answer: they must carry no
/// account value. Scoped to these names because other cells legitimately
/// contain `@` (`codex/turn-tools.ndjson`).
#[test]
fn model_list_fixtures_hold_no_account_values() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/coding_agent");
    let mut checked = 0;
    for (folder, prefixes) in [
        ("claude", &["initialize-", "list-models-"][..]),
        ("codex", &["model-list-"][..]),
    ] {
        for entry in std::fs::read_dir(root.join(folder)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !prefixes.iter().any(|prefix| name.starts_with(prefix)) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains('@'), "{name} contains an `@`");
            for key in ["account", "email", "organization"] {
                assert!(
                    !text.contains(&format!("\"{key}\"")),
                    "{name} contains an `{key}` key"
                );
            }
            checked += 1;
        }
    }
    assert!(checked >= 6, "only {checked} fixture files were checked");
}

#[cfg(unix)]
mod claude {
    use biorouter::agents::effort::ReasoningEffort;
    use biorouter::conversation::message::Message;
    use biorouter::model::ModelConfig;
    use biorouter::providers::base::Provider;
    use biorouter::providers::claude_code::{ClaudeCodeProvider, CLAUDE_CODE_DEFAULT_MODEL};
    use biorouter::providers::coding_agent::catalog::{self, CatalogReason, CatalogSource};
    use biorouter::providers::coding_agent::CodingAgentKind;
    use biorouter::providers::errors::ProviderError;
    use serde_json::{json, Value};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const SIGNED_IN: &str =
        include_str!("fixtures/coding_agent/claude/initialize-2.1.337-signed-in.json");
    const SIGNED_OUT: &str =
        include_str!("fixtures/coding_agent/claude/initialize-2.1.337-signed-out.json");
    const LIST_MODELS: &str = include_str!("fixtures/coding_agent/claude/list-models-2.1.323.json");
    const ERROR: &str = include_str!("fixtures/coding_agent/claude/initialize-error.json");

    /// Present in the test's environment, so the scrub is what keeps it from
    /// the listing child.
    const API_KEY: &str = "sk-ant-fixture-never-passed";

    const SCRIPT: &str = r#"#!/usr/bin/env python3
import json, os, sys
with open(__CONFIG__) as handle:
    config = json.load(handle)
out = config["dir"]

def record(name, value):
    with open(os.path.join(out, name), "a") as handle:
        handle.write(json.dumps(value) + "\n")

def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()

args = sys.argv[1:]
if args == ["--version"]:
    print(config["version"])
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps(config["auth"]))
    sys.exit(0 if config["auth"].get("loggedIn") else 1)

listing = "--system-prompt" not in args and "--system-prompt-file" not in args
record("spawns.jsonl", {
    "argv": args,
    "pid": os.getpid(),
    "cwd": os.getcwd(),
    "cwd_entries": os.listdir("."),
    "api_key": "ANTHROPIC_API_KEY" in os.environ,
    "listing": listing,
})
if not listing:
    sys.stdin.read()
    send({"type": "system", "subtype": "init", "apiKeySource": "none"})
    send({"type": "result", "subtype": "success", "is_error": False,
          "result": "fixture answer", "usage": {}})
    sys.exit(0)

mode = config["mode"]
if mode == "early_exit":
    sys.stderr.write("fixture: leaving before the request\n")
    sys.exit(0)
send({"type": "system", "subtype": "fixture_noise"})
while True:
    line = sys.stdin.readline()
    if not line:
        break
    message = json.loads(line)
    record("requests.jsonl", message)
    if message.get("type") == "user":
        open(os.path.join(out, "USER_MESSAGE_SEEN"), "w").close()
        sys.exit(3)
    if message.get("type") != "control_request":
        continue
    request_id = message["request_id"]
    subtype = message["request"]["subtype"]
    if mode == "ignore":
        continue
    if mode == "crash":
        sys.stdout.write('{"type":"control_resp')
        sys.stdout.flush()
        os._exit(70)
    send({"type": "control_response", "response": {"subtype": "success",
          "request_id": "someone-else", "response": {"models": [
              {"value": "decoy", "resolvedModel": "decoy-model"}]}}})
    if (mode == "init_error" and subtype == "initialize") or mode == "both_error":
        frame = config["error"]
        frame["response"]["request_id"] = request_id
        send(frame)
        continue
    body = {"models": config["models"], "commands": []}
    if subtype == "initialize":
        body["account"] = config["account"]
    send({"type": "control_response", "response": {"subtype": "success",
          "request_id": request_id, "response": body}})
"#;

    struct FakeClaude {
        home: tempfile::TempDir,
        command: PathBuf,
    }

    impl FakeClaude {
        fn new(mode: &str, models: Value) -> Self {
            Self::with(mode, models, json!({}), signed_in())
        }

        fn with(mode: &str, models: Value, account: Value, auth: Value) -> Self {
            let home = tempfile::tempdir().unwrap();
            let command = home.path().join("claude-fixture");
            let config = home.path().join("config.json");
            std::fs::write(
                &config,
                json!({
                    "dir": home.path(),
                    "mode": mode,
                    "models": models,
                    "account": account,
                    "auth": auth,
                    "error": serde_json::from_str::<Value>(ERROR).unwrap(),
                    "version": "2.1.337 (Claude Code)",
                })
                .to_string(),
            )
            .unwrap();
            let script = SCRIPT.replace(
                "__CONFIG__",
                &serde_json::to_string(&config.to_string_lossy()).unwrap(),
            );
            // Written by another process so a parallel test cannot inherit a
            // writable executable.
            let mut writer = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
                .arg(&command)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            writer
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            assert!(writer.wait().unwrap().success());
            Self { home, command }
        }

        fn home(&self) -> &Path {
            self.home.path()
        }

        fn lines(&self, name: &str) -> Vec<Value> {
            std::fs::read_to_string(self.home().join(name))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }

        fn listings(&self) -> Vec<Value> {
            self.lines("spawns.jsonl")
                .into_iter()
                .filter(|spawn| spawn["listing"] == true)
                .collect()
        }

        fn turns(&self) -> Vec<Value> {
            self.lines("spawns.jsonl")
                .into_iter()
                .filter(|spawn| spawn["listing"] == false)
                .collect()
        }

        fn request_subtypes(&self) -> Vec<String> {
            self.lines("requests.jsonl")
                .iter()
                .map(|request| {
                    request["request"]["subtype"]
                        .as_str()
                        .unwrap_or("?")
                        .to_string()
                })
                .collect()
        }

        fn provider(&self, model: &str) -> ClaudeCodeProvider {
            ClaudeCodeProvider::for_tests(self.command.clone(), model)
        }

        fn env(&self) -> env_lock::EnvGuard<'static> {
            env_lock::lock_env([
                ("BIOROUTER_PATH_ROOT", self.home().to_str()),
                ("CLAUDE_CODE_COMMAND", self.command.to_str()),
                ("ANTHROPIC_API_KEY", Some(API_KEY)),
                ("BIOROUTER_CONTEXT_LIMIT", None),
            ])
        }

        fn assert_no_prompt_was_sent(&self) {
            assert!(
                !self.home().join("USER_MESSAGE_SEEN").exists(),
                "a listing must never send a user message"
            );
            for request in self.lines("requests.jsonl") {
                assert_eq!(request["type"], "control_request", "{request}");
            }
        }
    }

    fn signed_in() -> Value {
        json!({"loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "max"})
    }

    fn models(fixture: &str) -> Value {
        serde_json::from_str::<Value>(fixture).unwrap()["models"].clone()
    }

    fn row(value: &str, resolved: Option<&str>) -> Value {
        let mut row = json!({
            "value": value,
            "displayName": value,
            "supportsEffort": true,
            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"],
        });
        if let Some(resolved) = resolved {
            row["resolvedModel"] = Value::from(resolved);
        }
        row
    }

    fn pid_is_gone(pid: u64) -> bool {
        !std::process::Command::new("/bin/sh")
            .args(["-c", &format!("kill -0 {pid} 2>/dev/null")])
            .status()
            .unwrap()
            .success()
    }

    fn bundled_ids() -> Vec<String> {
        ClaudeCodeProvider::metadata()
            .known_models
            .into_iter()
            .map(|model| model.name)
            .collect()
    }

    static LOGS: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();

    /// Every log line the test binary writes, from every thread.
    fn logs() -> &'static Mutex<Vec<u8>> {
        static INSTALLED: OnceLock<()> = OnceLock::new();
        let captured = LOGS.get_or_init(Default::default);
        INSTALLED.get_or_init(|| {
            struct Capture;
            impl std::io::Write for Capture {
                fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                    if let Some(captured) = LOGS.get() {
                        captured.lock().unwrap().extend_from_slice(bytes);
                    }
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(|| Capture)
                .finish();
            let _ = tracing::subscriber::set_global_default(subscriber);
        });
        captured
    }

    #[tokio::test]
    async fn a_listing_asks_initialize_with_the_turns_isolation_and_never_a_prompt() {
        let fake = FakeClaude::new("ok", models(SIGNED_IN));
        let _env = fake.env();
        let provider = fake.provider(CLAUDE_CODE_DEFAULT_MODEL);

        let ids = provider.fetch_supported_models().await.unwrap().unwrap();
        assert_eq!(
            ids,
            [
                "claude-opus-5-5",
                "claude-fable-5-2",
                "claude-sonnet-5-5",
                "claude-haiku-5-5"
            ]
        );

        let listings = fake.listings();
        assert_eq!(listings.len(), 1, "one listing child");
        let listing = &listings[0];
        let argv: Vec<&str> = listing["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        for pair in [
            ["--input-format", "stream-json"],
            ["--output-format", "stream-json"],
            ["--setting-sources", ""],
            ["--tools", ""],
        ] {
            assert!(
                argv.windows(2).any(|window| window == pair),
                "{pair:?} missing from {argv:?}"
            );
        }
        for flag in [
            "-p",
            "--verbose",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(argv.contains(&flag), "{flag} missing from {argv:?}");
        }
        for flag in ["--bare", "--model", "--mcp-config", "--effort"] {
            assert!(!argv.contains(&flag), "{flag} must not reach a listing");
        }
        assert_eq!(
            listing["api_key"], false,
            "ANTHROPIC_API_KEY reached the child"
        );
        assert_eq!(
            listing["cwd_entries"],
            json!([]),
            "the child starts in an empty folder"
        );
        let cwd = PathBuf::from(listing["cwd"].as_str().unwrap());
        assert_ne!(cwd, std::env::current_dir().unwrap());
        assert!(!cwd.exists(), "the listing's folder is removed afterwards");
        assert!(pid_is_gone(listing["pid"].as_u64().unwrap()));

        assert_eq!(fake.request_subtypes(), ["initialize"]);
        fake.assert_no_prompt_was_sent();

        let read = provider.model_catalogue().await.unwrap().unwrap();
        assert_eq!(read.source, CatalogSource::Cached);
        assert_eq!(read.signed_in, Some(true));
        let opus = &read.models[0];
        assert_eq!(opus.id, "claude-opus-5-5");
        assert_eq!(opus.aliases, ["default", "opus"]);
        assert!(opus.cli_default);
        assert_eq!(opus.display_name.as_deref(), Some("Opus"));
        assert_eq!(read.cli_default.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(fake.listings().len(), 1, "a cached read starts no child");
    }

    #[tokio::test]
    async fn fable_is_listed_by_its_plain_id_and_a_turn_sends_that_id() {
        for (fixture, alias) in [(SIGNED_IN, "claude-fable-5-2[1m]"), (SIGNED_OUT, "fable")] {
            let fake = FakeClaude::new("ok", models(fixture));
            let _env = fake.env();
            let read = fake
                .provider(CLAUDE_CODE_DEFAULT_MODEL)
                .model_catalogue()
                .await
                .unwrap()
                .unwrap();
            let fable = read
                .models
                .iter()
                .find(|model| model.answers_to(alias))
                .expect("the fable row");
            assert_eq!(fable.id, "claude-fable-5-2");

            let model = ModelConfig::new(&fable.id).unwrap();
            fake.provider(&fable.id)
                .complete_with_model(
                    &model,
                    "fixture system",
                    &[Message::user().with_text("fixture question")],
                    &[],
                )
                .await
                .unwrap();
            let turns = fake.turns();
            let argv: Vec<&str> = turns[0]["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap())
                .collect();
            assert!(
                argv.windows(2)
                    .any(|window| window == ["--model", "claude-fable-5-2"]),
                "{argv:?}"
            );
            assert!(!argv.contains(&alias));
        }
    }

    #[tokio::test]
    async fn a_row_with_no_resolved_model_is_dropped_and_none_left_gives_the_bundled_list() {
        let fake = FakeClaude::new(
            "ok",
            json!([
                row("mystery", None),
                row("default", Some("claude-sonnet-5-5")),
                row("sonnet", Some("claude-sonnet-5-5")),
            ]),
        );
        let _env = fake.env();
        let read = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .model_catalogue()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.source, CatalogSource::Live);
        assert_eq!(read.ids(), ["claude-sonnet-5-5"]);
        assert_eq!(read.reason, Some(CatalogReason::OwnerDefaultNotOffered));
        drop(_env);

        let fake = FakeClaude::new("ok", json!([row("mystery", None), row("other", None)]));
        let _env = fake.env();
        let read = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .model_catalogue()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.source, CatalogSource::Bundled);
        assert_eq!(read.reason, Some(CatalogReason::DidNotAnswer));
        assert_eq!(read.ids(), bundled_ids());
    }

    #[tokio::test]
    async fn a_refused_initialize_falls_back_to_list_models() {
        let fake = FakeClaude::new("init_error", models(LIST_MODELS));
        let _env = fake.env();
        let read = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .model_catalogue()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.source, CatalogSource::Live);
        assert_eq!(read.ids(), bundled_ids());
        assert_eq!(fake.request_subtypes(), ["initialize", "list_models"]);
        fake.assert_no_prompt_was_sent();
    }

    #[tokio::test]
    async fn a_cli_that_answers_neither_request_is_killed_at_the_bound() {
        let fake = FakeClaude::new("ignore", models(SIGNED_IN));
        let _env = fake.env();
        let provider = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .with_list_bound_for_tests(Duration::from_millis(800));
        let started = Instant::now();
        let read = provider.model_catalogue().await.unwrap().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "took {:?}",
            started.elapsed()
        );
        assert_eq!(read.source, CatalogSource::Bundled);
        assert_eq!(read.ids(), bundled_ids());
        let listings = fake.listings();
        assert_eq!(listings.len(), 1);
        assert!(
            pid_is_gone(listings[0]["pid"].as_u64().unwrap()),
            "the silent child was not reaped"
        );
        assert_eq!(fake.request_subtypes(), ["initialize"]);
        fake.assert_no_prompt_was_sent();
    }

    #[tokio::test]
    async fn both_requests_refused_an_early_exit_or_a_crash_gives_the_bundled_list() {
        for mode in ["both_error", "early_exit", "crash"] {
            let fake = FakeClaude::new(mode, models(SIGNED_IN));
            let _env = fake.env();
            let read = fake
                .provider(CLAUDE_CODE_DEFAULT_MODEL)
                .model_catalogue()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(read.source, CatalogSource::Bundled, "{mode}");
            assert_eq!(read.reason, Some(CatalogReason::DidNotAnswer), "{mode}");
            assert_eq!(read.ids(), bundled_ids(), "{mode}");
            let listings = fake.listings();
            assert_eq!(listings.len(), 1, "{mode}");
            assert!(pid_is_gone(listings[0]["pid"].as_u64().unwrap()), "{mode}");
            fake.assert_no_prompt_was_sent();
        }
    }

    #[tokio::test]
    async fn a_new_model_is_listed_with_200k_and_the_standard_effort() {
        let mut rows = models(SIGNED_IN).as_array().unwrap().clone();
        rows.push(row("claude-opus-5-6", Some("claude-opus-5-6")));
        let mut no_effort = row("plain", Some("claude-plain-fixture"));
        no_effort["supportsEffort"] = Value::Bool(false);
        rows.push(no_effort);
        let fake = FakeClaude::new("ok", Value::Array(rows));
        let _env = fake.env();

        let listed = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .fetch_recommended_models()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(listed[0], CLAUDE_CODE_DEFAULT_MODEL);
        assert!(
            listed.iter().any(|id| id == "claude-opus-5-6"),
            "a model the registry does not know must not be filtered out: {listed:?}"
        );
        assert!(listed.iter().any(|id| id == "claude-plain-fixture"));

        let provider = fake.provider("claude-opus-5-6");
        assert_eq!(provider.get_model_config().context_limit, Some(200_000));

        let turn_effort = |turn: &Value| {
            let argv: Vec<String> = turn["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap().to_string())
                .collect();
            argv.iter()
                .position(|arg| arg == "--effort")
                .map(|index| argv[index + 1].clone())
        };
        for (model, effort, expected) in [
            ("claude-opus-5-6", None, Some("high")),
            ("claude-opus-5-6", Some(ReasoningEffort::Deep), Some("max")),
            ("claude-opus-5-6", Some(ReasoningEffort::Quick), Some("low")),
            ("claude-plain-fixture", Some(ReasoningEffort::Deep), None),
        ] {
            let config = ModelConfig::new(model)
                .unwrap()
                .with_reasoning_effort(effort);
            fake.provider(model)
                .complete_with_model(
                    &config,
                    "fixture system",
                    &[Message::user().with_text("fixture question")],
                    &[],
                )
                .await
                .unwrap();
            let turns = fake.turns();
            assert_eq!(
                turn_effort(turns.last().unwrap()).as_deref(),
                expected,
                "{model} {effort:?}"
            );
        }
        assert_eq!(fake.listings().len(), 1, "turns read the cached row");
    }

    #[tokio::test]
    async fn an_api_key_sign_in_is_refused_and_a_signed_out_cli_is_not_asked() {
        let fake = FakeClaude::with(
            "ok",
            models(SIGNED_IN),
            json!({}),
            json!({"loggedIn": true, "authMethod": "api_key"}),
        );
        let _env = fake.env();
        let result = fake
            .provider(CLAUDE_CODE_DEFAULT_MODEL)
            .fetch_supported_models()
            .await;
        assert!(matches!(result, Err(ProviderError::Authentication(_))));
        assert!(fake.listings().is_empty());
        drop(_env);

        let fake = FakeClaude::with(
            "ok",
            models(SIGNED_IN),
            json!({}),
            json!({"loggedIn": false}),
        );
        let _env = fake.env();
        let provider = fake.provider(CLAUDE_CODE_DEFAULT_MODEL);
        assert_eq!(
            provider.fetch_supported_models().await.unwrap().unwrap(),
            bundled_ids()
        );
        let read = provider.model_catalogue().await.unwrap().unwrap();
        assert_eq!(read.reason, Some(CatalogReason::SignedOut));
        assert_eq!(read.signed_in, Some(false));
        assert!(fake.listings().is_empty());
        assert!(provider.check_credentials().await.is_err());
    }

    /// The `initialize` answer carries an `account` object. Built here at run
    /// time, so no fixture holds it, and then looked for everywhere a listing
    /// could leave a trace: the route body (`CatalogRead` as JSON), the disk
    /// copy and every log line the process wrote.
    #[tokio::test]
    async fn the_account_never_reaches_a_route_body_the_disk_copy_or_a_log() {
        let logs = logs();
        let marker = format!(
            "{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let email = format!("person-{marker}@example.invalid");
        let organization = format!("Fixture Lab {marker}");
        let fake = FakeClaude::with(
            "ok",
            models(SIGNED_IN),
            json!({
                "email": email,
                "organization": organization,
                "subscriptionType": "max",
                "tokenSource": "claude.ai",
            }),
            signed_in(),
        );
        let _env = fake.env();
        let provider = fake.provider(CLAUDE_CODE_DEFAULT_MODEL);
        let live = provider.model_catalogue().await.unwrap().unwrap();
        assert_eq!(live.source, CatalogSource::Live);
        let cached = provider.model_catalogue().await.unwrap().unwrap();
        let ids = provider.fetch_supported_models().await.unwrap().unwrap();

        let disk = std::fs::read_to_string(catalog::disk_path(CodingAgentKind::ClaudeCode, None))
            .expect("the signed-in answer is kept on disk");
        let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
        for (surface, text) in [
            ("live route body", serde_json::to_string(&live).unwrap()),
            ("cached route body", serde_json::to_string(&cached).unwrap()),
            ("picker ids", serde_json::to_string(&ids).unwrap()),
            ("disk copy", disk),
            ("logs", logged),
        ] {
            assert!(!text.contains(&marker), "the account reached the {surface}");
            assert!(
                !text.contains("example.invalid"),
                "the account reached the {surface}"
            );
        }
    }
}
