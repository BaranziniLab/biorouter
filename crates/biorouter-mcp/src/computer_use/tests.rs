//! The wrapper end to end against a stand-in engine (a shell script that answers each command
//! from a fixture file and records its command line), with stubbed host probes. Nothing here
//! touches the real desktop.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};

const ENGINE: &str = r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/calls.log"
printf '%s\n' "$AGENT_DESKTOP_HOME" > "$dir/home"
cmd=$1
for last; do :; done
if [ "$cmd" = screenshot ]; then cp "$dir/shot.png" "$last"; fi
if [ -f "$dir/block-$cmd" ]; then
  trap 'echo released > "$dir/released"; exit 0' TERM
  echo $$ > "$dir/blocked.pid"
  # `wait` returns at once for a trapped signal; a bare `sleep 1` holds the trap until it ends.
  while :; do sleep 1 & wait $!; done
fi
# Time passes on the clock of the test, by as many seconds as this says (`move_clock`).
pass() {
  echo "$1" > "$dir/passed.new"
  mv "$dir/passed.new" "$dir/passed"
  while [ -f "$dir/passed" ]; do sleep 0.01; done
}
if [ "$cmd" = is ] && [ -f "$dir/hangs" ] && grep -qxF -- "$last" "$dir/hangs"; then
  while :; do pass 1; done
fi
if [ "$cmd" = is ] && [ -f "$dir/takes" ]; then
  read -r seconds < "$dir/takes" || :
  pass "$seconds"
fi
if [ "$cmd" = is ] && [ -f "$dir/unread" ] && grep -qxF -- "$last" "$dir/unread"; then
  echo '{"version":"2.6","ok":false,"command":"is","error":{"code":"STALE_REF","message":"gone"}}'
elif [ "$cmd" = is ] && [ -f "$dir/focused" ]; then
  read -r held < "$dir/focused" || :
  [ "$last" = "$held" ] && held=true || held=false
  echo '{"version":"2.6","ok":true,"command":"is","data":{"property":"focused","result":'$held'}}'
elif [ -f "$dir/$cmd.json" ]; then cat "$dir/$cmd.json"; else
  echo '{"version":"2.6","ok":true,"command":"'"$cmd"'","data":{"action":"'"$cmd"'","disposition":{"delivery":"delivered_verified","retry":"unsafe"}}}'
fi
"#;

struct Stub {
    owned: Vec<u32>,
    locked: AtomicBool,
    secure: AtomicBool,
}

impl HostProbe for Stub {
    fn identity(&self) -> Identity {
        Identity::from_parts(self.owned.clone(), None, HashMap::new())
    }
    fn screen_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }
    fn secure_input(&self) -> bool {
        self.secure.load(Ordering::SeqCst)
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    probe: Arc<Stub>,
    runtime: SessionRuntime,
    /// How long the last call took on the clock of the test.
    took: Duration,
}

/// Moves the stopped clock by the time that the stand-in engine says has passed.
async fn move_clock(engine: &Path) -> ! {
    let passed = engine.join("passed");
    loop {
        if let Ok(seconds) = std::fs::read_to_string(&passed) {
            let seconds = seconds.trim().parse().unwrap();
            tokio::time::advance(Duration::from_secs(seconds)).await;
            std::fs::remove_file(&passed).unwrap();
        }
        // While a blocking task runs, tokio does not move a stopped clock by itself.
        let pause = || std::thread::sleep(Duration::from_millis(5));
        tokio::task::spawn_blocking(pause).await.unwrap();
    }
}

fn envelope(command: &str, data: Value) -> String {
    json!({"version":"2.6","ok":true,"command":command,"data":data}).to_string()
}

fn window(id: &str, pid: u32, app: &str, title: &str, bounds: (f64, f64, f64, f64)) -> Value {
    json!({"id":id,"pid":pid,"app_name":app,"title":title,"visible":true,"minimized":false,
           "bounds":{"x":bounds.0,"y":bounds.1,"width":bounds.2,"height":bounds.3}})
}

impl Fixture {
    fn new(platform: Platform) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = dir.path().join("engine");
        std::fs::create_dir_all(&engine).unwrap();
        let executable = engine.join("agent-desktop");
        crate::test_sandbox::write_executable(&executable, ENGINE, 0o700);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2000, 1000)
            .write_to(&mut png, image::ImageOutputFormat::Png)
            .unwrap();
        std::fs::write(engine.join("shot.png"), png.into_inner()).unwrap();
        let fixture_files = [
            (
                "list-apps",
                envelope(
                    "list-apps",
                    json!({"apps":[
                        {"name":"TextEdit","bundle_id":"com.apple.TextEdit","pid":100},
                        {"name":"Biorouter","bundle_id":"com.electron.biorouter","pid":200},
                        {"name":"Terminal","bundle_id":"com.apple.Terminal","pid":300},
                        {"name":"System Settings","bundle_id":"com.apple.systempreferences","pid":400},
                        {"name":"SecurityAgent","bundle_id":"com.apple.SecurityAgent","pid":500},
                        {"name":"Finder","bundle_id":"com.apple.finder","pid":600}
                    ]}),
                ),
            ),
            (
                "list-windows",
                envelope(
                    "list-windows",
                    json!([
                        window(
                            "w1",
                            100,
                            "TextEdit",
                            "Untitled",
                            (100.0, 50.0, 1000.0, 500.0)
                        ),
                        window("wb", 200, "Biorouter", "Chat", (0.0, 0.0, 900.0, 700.0)),
                        window("wt", 300, "Terminal", "zsh", (10.0, 10.0, 500.0, 300.0)),
                        window(
                            "ws",
                            400,
                            "System Settings",
                            "Privacy & Security",
                            (20.0, 20.0, 600.0, 400.0)
                        ),
                        window("wf", 600, "Finder", "Desktop", (2000.0, 0.0, 500.0, 400.0))
                    ]),
                ),
            ),
            (
                "list-displays",
                envelope(
                    "list-displays",
                    json!([{"bounds":{"x":0.0,"y":0.0,"width":1440.0,"height":900.0},"id":"main","is_primary":true,"scale":2.0},
                                                   {"bounds":{"x":1440.0,"y":0.0,"width":1920.0,"height":1080.0},"id":"side","is_primary":false,"scale":1.0}]),
                ),
            ),
            (
                "snapshot",
                envelope(
                    "snapshot",
                    json!({"app":"TextEdit","complete":true,"snapshot_id":"s1",
                    "window":{"id":"w1","title":"Untitled"},
                    "tree":{"role":"window","name":"Untitled","children":[
                        {"role":"button","name":"Save","ref_id":"@s1:e1","available_actions":["Click"]},
                        {"role":"textfield","name":"Password","ref_id":"@s1:e2","states":["secure"]},
                        {"role":"textfield","name":"Body","ref_id":"@s1:e3","value":"hello"}
                    ]}}),
                ),
            ),
            (
                "screenshot",
                envelope(
                    "screenshot",
                    json!({"format":"png","width":2000,"height":1000,"scale_factor":2.0}),
                ),
            ),
        ];
        for (command, body) in fixture_files {
            std::fs::write(engine.join(format!("{command}.json")), body).unwrap();
        }
        let probe = Arc::new(Stub {
            owned: vec![200],
            locked: AtomicBool::new(false),
            secure: AtomicBool::new(false),
        });
        let runtime =
            SessionRuntime::for_tests(probe.clone(), platform, executable, dir.path().join("runs"));
        Self {
            dir,
            probe,
            runtime,
            took: Duration::ZERO,
        }
    }

    fn engine(&self) -> PathBuf {
        self.dir.path().join("engine")
    }

    fn set(&self, command: &str, body: &str) {
        std::fs::write(self.engine().join(format!("{command}.json")), body).unwrap();
    }

    fn engine_file(&self, name: &str, body: &str) {
        std::fs::write(self.engine().join(name), body).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.engine().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn clear_calls(&self) {
        let _ = std::fs::remove_file(self.engine().join("calls.log"));
    }

    async fn call(
        &mut self,
        tool: &str,
        arguments: Value,
        grant: Grant,
    ) -> Result<CallToolResult, ErrorData> {
        self.call_in("chat", "task-1", tool, arguments, grant).await
    }

    /// The clock stands still during a call, but for the time that the stand-in engine says has
    /// passed: no limit runs out because the computer is busy.
    async fn call_in(
        &mut self,
        chat: &str,
        generation: &str,
        tool: &str,
        arguments: Value,
        grant: Grant,
    ) -> Result<CallToolResult, ErrorData> {
        let engine = self.engine();
        let cancel = CancellationToken::new();
        tokio::time::pause();
        let start = Instant::now();
        let done = tokio::select! {
            done = self.runtime.call(chat, generation, tool, arguments, grant, cancel) => done,
            never = move_clock(&engine) => never,
        };
        self.took = start.elapsed();
        tokio::time::resume();
        done
    }

    async fn observe(&mut self, app: &str) {
        let result = self
            .call("get_app_state", json!({"app":app}), Grant::Observe)
            .await
            .unwrap();
        assert_ne!(result.is_error, Some(true), "{result:?}");
    }
}

fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|content| content.as_text().map(|text| text.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn refused(result: Result<CallToolResult, ErrorData>) -> String {
    match result {
        Err(error) => error.message.to_string(),
        // A protected field is refused with a result, which carries its kind.
        Ok(result) if result.structured_content.is_some() => {
            assert_eq!(result.is_error, Some(true));
            text(&result)
        }
        Ok(result) => panic!("expected a refusal, got {}", text(&result)),
    }
}

#[tokio::test]
async fn look_only_refuses_every_act_call_before_anything_runs() {
    let mut fx = Fixture::new(Platform::MacOs);
    for (tool, arguments) in [
        ("click", json!({"ref":"@s1:e1"})),
        ("type_text", json!({"ref":"@s1:e3","text":"x"})),
        ("drag", json!({"from_ref":"@s1:e1","to_ref":"@s1:e3"})),
        ("open_app", json!({"app":"TextEdit"})),
        ("press_key", json!({"app":"TextEdit","key":"return"})),
        (
            "perform_secondary_action",
            json!({"ref":"@s1:e1","action":"toggle"}),
        ),
    ] {
        assert_eq!(
            refused(fx.call(tool, arguments, Grant::Observe).await),
            LOOK_ONLY_REFUSAL,
            "{tool}"
        );
    }
    assert!(
        fx.calls().is_empty(),
        "nothing may run under a refused grant"
    );
    fx.observe("TextEdit").await;
    let expanded = fx
        .call(
            "perform_secondary_action",
            json!({"ref":"@s1:e1","action":"expand"}),
            Grant::Observe,
        )
        .await
        .unwrap();
    assert!(text(&expanded).starts_with("Performed expand."));
}

#[tokio::test]
async fn a_locked_screen_refuses_even_observing() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.probe.locked.store(true, Ordering::SeqCst);
    assert_eq!(
        refused(fx.call("list_apps", json!({}), Grant::Act).await),
        guard::LOCKED_REFUSAL
    );
    assert!(fx.calls().is_empty());
}

#[tokio::test]
async fn biorouter_and_security_prompts_are_never_observed_or_listed() {
    let mut fx = Fixture::new(Platform::MacOs);
    let apps = text(
        &fx.call("list_apps", json!({}), Grant::Observe)
            .await
            .unwrap(),
    );
    assert!(apps.contains("TextEdit (com.apple.TextEdit)"));
    assert!(!apps.contains("Biorouter ("), "{apps}");
    assert!(!apps.contains("SecurityAgent"));
    assert!(apps.contains("Biorouter itself and system security prompts are not listed"));
    assert!(apps.starts_with("<desktop-app app=\"running apps\" untrusted=\"true\">"));
    for app in ["Biorouter", "biorouter", "com.electron.biorouter"] {
        assert_eq!(
            refused(
                fx.call("get_app_state", json!({"app":app}), Grant::Observe)
                    .await
            ),
            guard::BIOROUTER_REFUSAL,
            "{app}"
        );
    }
    assert_eq!(
        refused(
            fx.call(
                "get_app_state",
                json!({"app":"SecurityAgent"}),
                Grant::Observe
            )
            .await
        ),
        guard::SECURITY_PROMPT_REFUSAL
    );
    assert_eq!(
        refused(
            fx.call("screen_capture", json!({"window_id":"wb"}), Grant::Observe)
                .await
        ),
        guard::BIOROUTER_REFUSAL
    );
    assert_eq!(
        refused(
            fx.call("open_app", json!({"app":"Biorouter"}), Grant::Act)
                .await
        ),
        guard::BIOROUTER_REFUSAL
    );
    assert!(!fx
        .calls()
        .iter()
        .any(|call| call.starts_with("snapshot") || call.starts_with("screenshot")));
    let windows = text(
        &fx.call("screen_capture", json!({"list_only":true}), Grant::Observe)
            .await
            .unwrap(),
    );
    assert!(windows.contains("window_id w1"));
    assert!(!windows.contains("window_id wb"), "{windows}");
    assert!(windows.contains("display 0: 1440 by 900 points (main)"));
    let missing = refused(
        fx.call(
            "get_app_state",
            json!({"app":"Nonexistent"}),
            Grant::Observe,
        )
        .await,
    );
    assert!(missing.contains("computer_use_app_not_found"));
}

#[tokio::test]
async fn references_must_come_from_this_chats_current_task() {
    let mut fx = Fixture::new(Platform::MacOs);
    let never = refused(fx.call("click", json!({"ref":"@s1:e1"}), Grant::Act).await);
    assert!(never.contains("computer_use_stale_reference"), "{never}");
    fx.observe("TextEdit").await;
    let snapshot_call = fx
        .calls()
        .into_iter()
        .find(|call| call.starts_with("snapshot"))
        .unwrap();
    assert!(snapshot_call.contains("--app=TextEdit"));
    assert!(snapshot_call.contains("--session=task-1"));
    // The text beside a box says what the box is, so it is asked for and left out here.
    assert!(!snapshot_call.contains("--interactive-only"));
    fx.clear_calls();
    let clicked = fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .unwrap();
    assert_eq!(text(&clicked), "Clicked. Delivered and verified.");
    assert_eq!(fx.calls(), ["click --session=task-1 -- @s1:e1"]);
    // Another chat on the same connection is refused outright.
    let other = refused(
        fx.call_in(
            "other-chat",
            "task-1",
            "click",
            json!({"ref":"@s1:e1"}),
            Grant::Act,
        )
        .await,
    );
    assert!(other.contains("session_mismatch"));
    // A new grant generation starts a new task: the old references are gone.
    let next = refused(
        fx.call_in(
            "chat",
            "task-2",
            "click",
            json!({"ref":"@s1:e1"}),
            Grant::Act,
        )
        .await,
    );
    assert!(next.contains("computer_use_stale_reference"));
}

/// Every way to put something in, take something out of or copy a protected field.
async fn every_act_on_the_field_is_refused(fx: &mut Fixture, field: &str, because: &str) {
    let secondary = |action: &str| json!({"ref":field,"action":action,"option":"x"});
    for (tool, arguments, did_not) in [
        (
            "type_text",
            json!({"ref":field,"text":"hunter2"}),
            "Did not type in",
        ),
        (
            "set_value",
            json!({"ref":field,"value":"hunter2"}),
            "Did not set",
        ),
        (
            "perform_secondary_action",
            secondary("clear"),
            "Did not clear",
        ),
        (
            "perform_secondary_action",
            secondary("select"),
            "Did not choose anything in",
        ),
        (
            "perform_secondary_action",
            secondary("show_menu"),
            "Did not open the menu of",
        ),
        (
            "click",
            json!({"ref":field,"button":"right"}),
            "Did not open the menu of",
        ),
        (
            "drag",
            json!({"from_ref":field,"to_ref":"@s1:e3"}),
            "Did not drag from",
        ),
        (
            "drag",
            json!({"from_ref":"@s1:e3","to_ref":field}),
            "Did not drop on",
        ),
    ] {
        let refusal = fx.call(tool, arguments, Grant::Act).await.unwrap();
        assert_eq!(refusal.is_error, Some(true));
        assert_eq!(
            text(&refusal),
            format!(
                "Protected field, left for the person: {did_not} \"Password\": {because}. Only \
                 this field is blocked. Fill in the other fields, then ask the person to enter \
                 this one. Do not use another tool for it."
            )
        );
        assert_eq!(
            refusal.structured_content,
            Some(json!({"error":{"kind":"permission_denied","retryable":false}}))
        );
    }
}

/// A form with one field beside an ordinary one, as the engine reports it.
fn form(field: Value) -> String {
    envelope(
        "snapshot",
        json!({"app":"TextEdit","complete":true,"snapshot_id":"s1",
        "window":{"id":"w1","title":"Untitled"},
        "tree":{"role":"window","name":"Untitled","children":[
            {"role":"button","name":"Show password","ref_id":"@s1:e1"},
            field,
            {"role":"textfield","name":"Quality","ref_id":"@s1:e3","value":"28",
             "bounds":{"x":200.0,"y":100.0,"width":100.0,"height":20.0}}
        ]}}),
    )
}

fn shown_password() -> Value {
    json!({"role":"textfield","name":"Password","ref_id":"@s1:e2","value":"invented",
           "bounds":{"x":200.0,"y":200.0,"width":100.0,"height":20.0}})
}

#[tokio::test]
async fn a_password_shown_as_text_is_still_left_to_the_person() {
    let mut fx = Fixture::new(Platform::MacOs);
    // Never seen hidden: its name says what it is.
    fx.set("snapshot", &form(shown_password()));
    fx.observe("TextEdit").await;
    fx.clear_calls();
    every_act_on_the_field_is_refused(&mut fx, "@s1:e2", "its name asks for a password").await;
    // Seen hidden first.
    fx.set(
        "snapshot",
        &form(json!({"role":"textfield","name":"Password","ref_id":"@s1:e2","states":["secure"]})),
    );
    fx.observe("TextEdit").await;
    fx.set("snapshot", &form(shown_password()));
    fx.observe("TextEdit").await;
    fx.clear_calls();
    every_act_on_the_field_is_refused(
        &mut fx,
        "@s1:e2",
        "it is a password field, shown as text now",
    )
    .await;
    assert!(fx.calls().is_empty());
    // What the engine reads back after a click on it stays out of the answer too.
    fx.set(
        "click",
        &envelope(
            "click",
            json!({"disposition":{"delivery":"delivered_verified"},"post_state":{"value":"invented"}}),
        ),
    );
    let clicked = fx
        .call("click", json!({"ref":"@s1:e2"}), Grant::Act)
        .await
        .unwrap();
    assert!(!text(&clicked).contains("invented"), "{}", text(&clicked));
}

/// A box without a name is judged by the text beside it. A search does not return that text, so
/// the window is read once more, and what the box holds stays out of every answer.
#[tokio::test]
async fn a_search_for_a_box_without_a_name_reads_the_window_too() {
    let mut fx = Fixture::new(Platform::MacOs);
    let boxes = |id: u8| {
        json!([
            {"role":"statictext","value":"Password:"},
            {"role":"textfield","ref_id":format!("@s{id}:e1"),"value":"zebra-41"},
            {"role":"statictext","value":"Quality:"},
            {"role":"textfield","ref_id":format!("@s{id}:e2"),"value":"28"},
            {"role":"row","ref_id":format!("@s{id}:e3"),"name":"zebra-41, edit"}
        ])
    };
    let window = json!({"app":"TextEdit","complete":true,"window":{"id":"w1","title":"Untitled"},
        "tree":{"role":"window","name":"Untitled","children":boxes(1)}});
    fx.set("snapshot", &envelope("snapshot", window));
    fx.set(
        "find",
        &envelope(
            "find",
            json!({"matches":boxes(2),"total_matches":5,"truncated":false}),
        ),
    );
    let found = fx
        .call(
            "find_elements",
            json!({"app":"TextEdit","role":"textfield"}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert!(!text(&found).contains("zebra-41"), "{}", text(&found));
    assert!(text(&found).contains("value=\"28\""), "{}", text(&found));
    let looks = |fx: &Fixture| {
        let calls = fx.calls();
        calls
            .iter()
            .filter(|call| call.starts_with("snapshot"))
            .count()
    };
    assert_eq!(looks(&fx), 1);
    let refusal = fx
        .call("set_value", json!({"ref":"@s2:e1","value":"x"}), Grant::Act)
        .await
        .unwrap();
    assert!(text(&refusal).starts_with(crate::protected_fields::REPLY));
    let typed = fx
        .call(
            "set_value",
            json!({"ref":"@s2:e2","value":"30"}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert_ne!(typed.is_error, Some(true), "{}", text(&typed));
    // What the engine reads back after a click beside the field.
    fx.set(
        "click",
        &envelope(
            "click",
            json!({"disposition":{"delivery":"delivered_verified"},
                   "post_state":{"value":"zebra-41, edit"}}),
        ),
    );
    let clicked = fx
        .call("click", json!({"ref":"@s2:e3"}), Grant::Act)
        .await
        .unwrap();
    assert!(
        text(&clicked).contains("(hidden), edit"),
        "{}",
        text(&clicked)
    );
    assert!(!text(&clicked).contains("zebra-41"));
}

/// The person's own report: a measurement called "Quality" was refused as if it were a secret.
#[tokio::test]
async fn an_ordinary_field_beside_a_password_field_takes_text() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.set("snapshot", &form(shown_password()));
    fx.observe("TextEdit").await;
    fx.clear_calls();
    for (tool, arguments) in [
        ("type_text", json!({"ref":"@s1:e3","text":"28"})),
        ("set_value", json!({"ref":"@s1:e3","value":"28"})),
        (
            "perform_secondary_action",
            json!({"ref":"@s1:e3","action":"clear"}),
        ),
    ] {
        let done = fx.call(tool, arguments, Grant::Act).await.unwrap();
        assert_ne!(done.is_error, Some(true), "{tool}: {}", text(&done));
    }
    assert_eq!(fx.calls().len(), 3);
}

/// The window of the fixture app that the hosted drive uses (`tests/computer_use_fixture.rs`), as
/// Linux reports it and as Windows does, where the password box has no name. Each tool that types,
/// sets, clears, presses keys, reads or takes a picture is asked.
#[tokio::test]
async fn a_named_box_beside_a_hidden_password_box_takes_text_from_every_tool() {
    for secret in [json!("FixtureSecret"), Value::Null] {
        let mut fx = Fixture::new(Platform::MacOs);
        let input = json!({"role":"textfield","name":"FixtureInput","ref_id":"@s1:e1",
            "value":"Typed by Copilot"});
        let title = "Biorouter Copilot Fixture";
        let window = json!({"app":"TextEdit","complete":true,"snapshot_id":"s1",
        "window":{"id":"w1","title":title},
        "tree":{"role":"window","name":title,"children":[
            input,
            {"role":"button","name":"Apply fixture","ref_id":"@s1:e2"},
            {"role":"checkbox","name":"Fixture option","ref_id":"@s1:e3"},
            {"role":"textfield","name":secret,"ref_id":"@s1:e4","states":["secure"]},
            {"role":"button","name":"Drag me","ref_id":"@s1:e5"}
        ]}});
        fx.set("snapshot", &envelope("snapshot", window));
        let matches = json!({"matches":[input],"total_matches":1,"truncated":false});
        fx.set("find", &envelope("find", matches));
        let focused = json!({"property":"focused","result":false});
        fx.set("is", &envelope("is", focused));
        for (tool, arguments) in [
            ("get_app_state", json!({"app":"TextEdit","max_depth":30})),
            (
                "find_elements",
                json!({"app":"TextEdit","name":"FixtureInput"}),
            ),
            ("get_app_state", json!({"app":"TextEdit"})),
        ] {
            let read = text(&fx.call(tool, arguments, Grant::Act).await.unwrap());
            let line = "[textfield] \"FixtureInput\" value=\"Typed by Copilot\"";
            assert!(read.contains(line), "{tool}: {read}");
        }
        for (tool, arguments) in [
            ("set_value", json!({"ref":"@s1:e1","value":"28"})),
            ("type_text", json!({"ref":"@s1:e1","text":"28"})),
            (
                "perform_secondary_action",
                json!({"ref":"@s1:e1","action":"clear"}),
            ),
            ("press_key", json!({"app":"TextEdit","key":"a"})),
            ("screen_capture", json!({"app":"TextEdit"})),
        ] {
            let done = fx.call(tool, arguments, Grant::Act).await.unwrap();
            assert_ne!(done.is_error, Some(true), "{tool}: {}", text(&done));
        }
        fx.observe("TextEdit").await;
        for (tool, arguments) in [
            ("set_value", json!({"ref":"@s1:e4","value":"28"})),
            ("type_text", json!({"ref":"@s1:e4","text":"28"})),
        ] {
            let refusal = refused(fx.call(tool, arguments, Grant::Act).await);
            assert!(
                refusal.starts_with("Protected field, left for the person:"),
                "{tool}: {refusal}"
            );
        }
        // The password box holds the keyboard.
        let focused = json!({"property":"focused","result":true});
        fx.set("is", &envelope("is", focused));
        let key = json!({"app":"TextEdit","key":"a"});
        assert_eq!(
            refused(fx.call("press_key", key, Grant::Act).await),
            guard::FOCUSED_PASSWORD_REFUSAL
        );
    }
}

/// An abbreviation found by its name is judged with the window it is in, which is read for it.
#[tokio::test]
async fn a_measurement_called_pwd_takes_text_and_a_sign_in_box_called_pwd_does_not() {
    for (beside, refused) in [("Quality", false), ("User name", true)] {
        let mut fx = Fixture::new(Platform::MacOs);
        let field = json!({"role":"textfield","name":"PWd","ref_id":"@s1:e1","value":""});
        let window = json!({"app":"TextEdit","complete":true,"window":{"id":"w1","title":"Untitled"},
        "tree":{"role":"window","name":"Untitled","children":[
            field, {"role":"textfield","name":beside,"ref_id":"@s1:e2"}
        ]}});
        fx.set("snapshot", &envelope("snapshot", window));
        fx.set(
            "find",
            &envelope(
                "find",
                json!({"matches":[field],"total_matches":1,"truncated":false}),
            ),
        );
        let found = fx
            .call(
                "find_elements",
                json!({"app":"TextEdit","name":"PWd"}),
                Grant::Act,
            )
            .await
            .unwrap();
        assert_ne!(found.is_error, Some(true), "{}", text(&found));
        let done = fx
            .call("type_text", json!({"ref":"@s1:e1","text":"11"}), Grant::Act)
            .await
            .unwrap();
        assert_eq!(
            done.is_error == Some(true),
            refused,
            "{beside}: {}",
            text(&done)
        );
    }
}

/// A picture has no way to leave a value out, so a window that shows one is not pictured.
#[tokio::test]
async fn a_window_that_shows_a_password_as_text_is_not_pictured() {
    let images = |result: &CallToolResult| {
        result
            .content
            .iter()
            .filter(|content| content.as_image().is_some())
            .count()
    };
    let mut fx = Fixture::new(Platform::MacOs);
    let picture = json!({"app":"TextEdit"});
    let state = json!({"app":"TextEdit","screenshot":true});
    // A password field that hides what is typed in it can be pictured.
    let hidden = fx
        .call("screen_capture", picture.clone(), Grant::Observe)
        .await
        .unwrap();
    assert_eq!(images(&hidden), 1);
    // The app shows it: no picture, and the pixels of the older one are gone.
    fx.set("snapshot", &form(shown_password()));
    fx.clear_calls();
    assert_eq!(
        refused(
            fx.call("screen_capture", picture.clone(), Grant::Observe)
                .await
        ),
        guard::SHOWN_SECRET_REFUSAL
    );
    let read = fx
        .call("get_app_state", state.clone(), Grant::Observe)
        .await
        .unwrap();
    assert_eq!(images(&read), 0);
    assert!(text(&read).contains("\"Quality\" value=\"28\""));
    assert!(text(&read).contains(guard::SHOWN_SECRET_REFUSAL));
    assert!(!text(&read).contains("invented"));
    // Another display than Biorouter's own window is on, with this window on it.
    set_windows(
        &fx,
        json!([window(
            "w1",
            100,
            "TextEdit",
            "Untitled",
            (1500.0, 50.0, 1000.0, 500.0)
        )]),
    );
    assert_eq!(
        refused(
            fx.call("screen_capture", json!({"display":1}), Grant::Observe)
                .await
        ),
        guard::SHOWN_SECRET_REFUSAL
    );
    assert!(
        !fx.calls().iter().any(|call| call.starts_with("screenshot")),
        "{:?}",
        fx.calls()
    );
    // The window cannot be read: no picture either, in an app known to have such a field.
    let unread = json!({"version":"2.6","ok":false,"command":"snapshot","error":{"code":"TIMEOUT","message":"slow"}});
    fx.set("snapshot", &unread.to_string());
    assert_eq!(
        refused(
            fx.call("screen_capture", picture.clone(), Grant::Observe)
                .await
        ),
        guard::UNREAD_PICTURE_REFUSAL
    );
    // An app that was never seen with one is still pictured: some have no readable elements.
    let mut plain = Fixture::new(Platform::MacOs);
    plain.set("snapshot", &unread.to_string());
    let seen = plain
        .call("screen_capture", picture, Grant::Observe)
        .await
        .unwrap();
    assert_eq!(images(&seen), 1);
}

/// Pixels say nothing about a field, so the wrapper asks where the protected ones are.
#[tokio::test]
async fn a_drag_by_pixels_cannot_start_or_end_in_a_protected_field() {
    let mut fx = Fixture::new(Platform::MacOs);
    let empty = |bounds: Value| {
        form(json!({"role":"textfield","name":"Password","ref_id":"@s1:e2","bounds":bounds}))
    };
    let place = json!({"x":200.0,"y":200.0,"width":100.0,"height":20.0});
    fx.set("snapshot", &empty(place));
    fx.call(
        "get_app_state",
        json!({"app":"TextEdit","screenshot":true}),
        Grant::Observe,
    )
    .await
    .unwrap();
    // The window is at (100, 50), and its picture is 1568 pixels for 1000 points.
    let pixel = |x: f64, y: f64| ((x - 100.0) * 1.568, (y - 50.0) * 1.568);
    let drag = |from: (f64, f64), to: (f64, f64)| {
        let (from, to) = (pixel(from.0, from.1), pixel(to.0, to.1));
        json!({"app":"TextEdit","from_x":from.0,"from_y":from.1,"to_x":to.0,"to_y":to.1})
    };
    let (secret, ordinary, elsewhere) = ((250.0, 210.0), (250.0, 110.0), (600.0, 400.0));
    fx.clear_calls();
    for arguments in [drag(secret, elsewhere), drag(ordinary, secret)] {
        assert_eq!(
            refused(fx.call("drag", arguments, Grant::Act).await),
            guard::POINT_REFUSAL
        );
    }
    assert!(!fx.calls().iter().any(|call| call.starts_with("drag")));
    let moved = fx
        .call("drag", drag(ordinary, elsewhere), Grant::Act)
        .await
        .unwrap();
    assert_ne!(moved.is_error, Some(true), "{}", text(&moved));
    // A field that does not say where it is could be under the pointer.
    fx.set("snapshot", &empty(Value::Null));
    assert_eq!(
        refused(fx.call("drag", drag(ordinary, elsewhere), Grant::Act).await),
        guard::POINT_REFUSAL
    );
}

/// The loop guards know a refusal about a protected field by its first words.
#[test]
fn every_refusal_about_a_protected_field_begins_with_the_same_words() {
    for text in [
        guard::FOCUSED_PASSWORD_REFUSAL,
        guard::TOO_MANY_PASSWORDS_REFUSAL,
        guard::SHOWN_SECRET_REFUSAL,
        guard::POINT_REFUSAL,
    ] {
        assert!(text.starts_with(crate::protected_fields::REPLY), "{text}");
    }
    // These are about the computer or the look, not about a field.
    for text in [
        guard::SECURE_INPUT_REFUSAL,
        guard::UNREAD_PICTURE_REFUSAL,
        guard::SLOW_CHECK_REFUSAL,
    ] {
        assert!(!text.starts_with(crate::protected_fields::REPLY));
    }
}

#[tokio::test]
async fn password_fields_are_never_typed_into_set_or_cleared() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("TextEdit").await;
    fx.clear_calls();
    every_act_on_the_field_is_refused(&mut fx, "@s1:e2", "it is a password field").await;
    assert!(fx.calls().is_empty());
    let typed = fx
        .call(
            "type_text",
            json!({"ref":"@s1:e3","text":"report"}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert!(text(&typed).starts_with("Typed the text."));
    assert_eq!(fx.calls(), ["type --session=task-1 --stdin -- @s1:e3"]);
}

#[tokio::test]
async fn secure_keyboard_input_stops_keys_and_text() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("TextEdit").await;
    fx.probe.secure.store(true, Ordering::SeqCst);
    for (tool, arguments) in [
        ("type_text", json!({"ref":"@s1:e3","text":"x"})),
        ("set_value", json!({"ref":"@s1:e3","value":"x"})),
        ("press_key", json!({"app":"TextEdit","key":"return"})),
    ] {
        assert_eq!(
            refused(fx.call(tool, arguments, Grant::Act).await),
            guard::SECURE_INPUT_REFUSAL,
            "{tool}"
        );
    }
    assert!(guard::SECURE_INPUT_REFUSAL.contains("The field you named is not the problem"));
    assert!(fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .is_ok());
}

/// `press_key` goes to the app's focused element, so a key is refused while a protected field
/// the observation recorded holds the keyboard. macOS has a secure input flag too, but it says
/// nothing about a field shown as text and cannot name the one that holds the keyboard.
#[tokio::test]
async fn keys_are_refused_while_a_recorded_password_field_holds_the_keyboard() {
    let focused = |result: bool| {
        envelope(
            "is",
            json!({"ref":"@s1:e2","property":"focused","result":result}),
        )
    };
    for platform in [Platform::MacOs, Platform::Windows, Platform::LinuxX11] {
        let mut fx = Fixture::new(platform);
        fx.observe("TextEdit").await;
        fx.probe.secure.store(true, Ordering::SeqCst);
        fx.set("is", &focused(true));
        fx.clear_calls();
        assert_eq!(
            refused(
                fx.call("press_key", json!({"app":"TextEdit","key":"a"}), Grant::Act)
                    .await
            ),
            guard::FOCUSED_PASSWORD_REFUSAL,
            "{platform:?}"
        );
        let calls = fx.calls();
        assert!(
            calls
                .iter()
                .any(|call| call == "is --session=task-1 --property=focused -- @s1:e2"),
            "{calls:?}"
        );
        assert!(
            !calls.iter().any(|call| call.starts_with("press")),
            "{calls:?}"
        );
        // Focus moved elsewhere: the key goes.
        fx.probe.secure.store(false, Ordering::SeqCst);
        fx.set("is", &focused(false));
        let pressed = fx
            .call("press_key", json!({"app":"TextEdit","key":"a"}), Grant::Act)
            .await
            .unwrap();
        assert_ne!(pressed.is_error, Some(true), "{pressed:?}");
        // A field the engine can no longer resolve counts as not focused.
        fx.set(
            "is",
            &json!({"version":"2.6","ok":false,"command":"is","error":{"code":"STALE_REF","message":"gone"}})
                .to_string(),
        );
        assert!(fx
            .call("press_key", json!({"app":"TextEdit","key":"a"}), Grant::Act)
            .await
            .is_ok());
    }
    // No protected field, nothing to ask.
    let mut plain = Fixture::new(Platform::MacOs);
    plain.set(
        "snapshot",
        &form(json!({"role":"textfield","name":"Signal strength","ref_id":"@s1:e2"})),
    );
    plain.observe("TextEdit").await;
    plain.set("is", &focused(true));
    plain.clear_calls();
    assert!(plain
        .call("press_key", json!({"app":"TextEdit","key":"a"}), Grant::Act)
        .await
        .is_ok());
    assert!(!plain.calls().iter().any(|call| call.starts_with("is ")));
}

/// A look at window `id`: a password box at each number of `passwords`, and at each of `shown` a
/// box that shows its text and is protected by its name. `status` is a line that has no reference.
fn boxes(look: &str, id: &str, passwords: &[usize], shown: &[usize], status: &str) -> String {
    let mut numbers: Vec<usize> = passwords.iter().chain(shown).copied().collect();
    numbers.sort_unstable();
    let mut children = vec![json!({"role":"statictext","value":status})];
    children.extend(numbers.iter().map(|number| {
        let mut field = json!({"role":"textfield","ref_id":format!("@{look}:e{number}"),
            "name":format!("Password {number}")});
        if passwords.contains(number) {
            field["states"] = json!(["secure"]);
        }
        field
    }));
    envelope(
        "snapshot",
        json!({"app":"TextEdit","complete":true,"snapshot_id":look,
            "window":{"id":id,"title":"Accounts"},
            "tree":{"role":"window","name":"Accounts","children":children}}),
    )
}

/// What one key press asks of the engine: whether it was refused and why, the references that were
/// asked about, and whether the key went.
async fn press(fx: &mut Fixture, focused: &str) -> (Option<String>, Vec<String>, bool) {
    fx.engine_file("focused", focused);
    fx.clear_calls();
    let key = json!({"app":"TextEdit","key":"a"});
    let done = fx.call("press_key", key, Grant::Act).await;
    let went = matches!(&done, Ok(result) if result.is_error != Some(true));
    let refusal = (!went).then(|| refused(done));
    let calls = fx.calls();
    let asked = calls
        .iter()
        .filter(|call| call.starts_with("is "))
        .filter_map(|call| call.split(" -- ").nth(1).map(str::to_owned))
        .collect();
    assert_eq!(went, calls.iter().any(|call| call.starts_with("press")));
    (refusal, asked, went)
}

fn numbered(look: &str, numbers: impl IntoIterator<Item = usize>) -> Vec<String> {
    let reference = |number| format!("@{look}:e{number}");
    numbers.into_iter().map(reference).collect()
}

const HELD: Option<&str> = Some(guard::FOCUSED_PASSWORD_REFUSAL);

/// What 1.96.0 asked about before a key on Windows and Linux, of all references to password boxes.
fn asked_before(passwords: &[String]) -> Vec<String> {
    let mut passwords = passwords.to_vec();
    passwords.sort();
    passwords.truncate(8);
    passwords
}

/// `first`, and then `rest` in its own order without what was in `first`.
fn in_turn(first: Vec<String>, rest: &[String]) -> Vec<String> {
    let more: Vec<String> = rest
        .iter()
        .filter(|reference| !first.contains(reference))
        .cloned()
        .collect();
    [first, more].concat()
}

/// The box that the app reports as its password box is asked about however many other protected
/// fields there are, wherever it stands and whichever look saw it.
#[tokio::test]
async fn a_password_box_that_holds_the_keyboard_is_found_among_many_protected_fields() {
    let nobody = "@s9:e999";
    for platform in [Platform::MacOs, Platform::Windows, Platform::LinuxX11] {
        // It is the last of thirteen, by number and as text.
        let mut fx = Fixture::new(platform);
        let shown: Vec<usize> = (1..=12).collect();
        fx.set("snapshot", &boxes("s1", "w1", &[99], &shown, ""));
        fx.observe("TextEdit").await;
        let (refusal, asked, _) = press(&mut fx, "@s1:e99").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");
        assert_eq!(asked, ["@s1:e99"]);
        // Nothing holds the keyboard: the password box, then eight of the others by number.
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went, "{platform:?}");
        assert_eq!(asked[0], "@s1:e99");
        assert_eq!(asked[1..], numbered("s1", 1..=8));
        let (refusal, ..) = press(&mut fx, "@s1:e8").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");

        // A newer look at another window of the app holds only other protected fields.
        fx.set("snapshot", &boxes("s2", "w2", &[], &shown, ""));
        fx.observe("TextEdit").await;
        let (refusal, asked, _) = press(&mut fx, "@s1:e99").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");
        assert_eq!(asked, ["@s1:e99"]);
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went, "{platform:?}");
        assert_eq!(asked[1..], numbered("s2", 1..=8));
    }
}

/// Every password box is asked about, or no key goes to the app.
#[tokio::test]
async fn no_key_goes_to_an_app_with_more_password_boxes_than_are_asked_about() {
    let nobody = "@s9:e999";
    let mut fx = Fixture::new(Platform::LinuxX11);
    let many: Vec<usize> = (1..=MAX_PASSWORDS_ASKED).collect();
    fx.set("snapshot", &boxes("s1", "w1", &many, &[], ""));
    fx.observe("TextEdit").await;
    let (_, asked, went) = press(&mut fx, nobody).await;
    assert!(went);
    let all = numbered("s1", 1..=MAX_PASSWORDS_ASKED);
    assert_eq!(asked, in_turn(asked_before(&all), &all));
    for number in [9, 10, MAX_PASSWORDS_ASKED] {
        let (refusal, ..) = press(&mut fx, &format!("@s1:e{number}")).await;
        assert_eq!(refusal.as_deref(), HELD, "{number}");
    }

    // One more, in another window.
    fx.set("snapshot", &boxes("s2", "w2", &[1], &[], ""));
    fx.observe("TextEdit").await;
    for focused in [nobody, "@s1:e32", "@s2:e1"] {
        let (refusal, _, went) = press(&mut fx, focused).await;
        assert_eq!(
            refusal.as_deref(),
            Some(guard::TOO_MANY_PASSWORDS_REFUSAL),
            "{focused}"
        );
        assert!(!went);
    }
}

/// A look that could not prove its references: the engine may refuse to read each of them.
fn unproven(look: &str) -> String {
    let mut look: Value = serde_json::from_str(look).unwrap();
    look["data"]["identity_unproven"] = json!(true);
    look.to_string()
}

async fn search(fx: &mut Fixture, look: &str, query: Value) {
    let found = json!({"role":"textfield","name":"Password 4","states":["secure"],
        "path":["window:Accounts"],"ref_id":format!("@{look}:e4")});
    let found = json!({"matches":[found],"total_matches":1,"truncated":false});
    fx.set("find", &envelope("find", found));
    let read = fx.call("find_elements", query, Grant::Observe).await;
    assert_ne!(read.unwrap().is_error, Some(true));
}

/// A long request looks at one window many times, and each look gives its password box a new
/// reference. While nothing in the window changed, the newest one is enough on macOS. Windows and
/// Linux ask about the first eight too.
#[tokio::test]
async fn looking_again_at_the_same_password_box_asks_about_the_newest_look() {
    let nobody = "@s9:e999";
    for platform in [Platform::MacOs, Platform::Windows] {
        let first = |passwords: &[String]| match platform {
            Platform::MacOs => Vec::new(),
            _ => asked_before(passwords),
        };
        let mut fx = Fixture::new(platform);
        let looks = MAX_PASSWORDS_ASKED + 8;
        let mut passwords = Vec::new();
        for look in 1..=looks {
            let look = format!("s{look}");
            fx.set("snapshot", &boxes(&look, "w1", &[4], &[], "Ready"));
            fx.observe("TextEdit").await;
            passwords.push(format!("@{look}:e4"));
        }
        let newest = format!("@s{looks}:e4");
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went);
        assert_eq!(
            asked,
            in_turn(first(&passwords), std::slice::from_ref(&newest))
        );
        let (refusal, ..) = press(&mut fx, &newest).await;
        assert_eq!(refusal.as_deref(), HELD);

        // The same things in another window, other words beside the box, and two searches, which do
        // not say which window they found it in. The newest look at each box comes first.
        fx.set("snapshot", &boxes("sa", "w2", &[4], &[], "Ready"));
        fx.observe("TextEdit").await;
        fx.set("snapshot", &boxes("sb", "w1", &[4], &[], "Saved"));
        fx.observe("TextEdit").await;
        let query = json!({"app":"TextEdit","name":"Password 4"});
        search(&mut fx, "sc", query.clone()).await;
        search(&mut fx, "sd", query).await;
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|look| format!("@s{look}:e4"));
        let newest_first = [d, b, a, c, newest];
        passwords.extend_from_slice(&newest_first[..4]);
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went);
        assert_eq!(asked, in_turn(first(&passwords), &newest_first));
        for reference in asked {
            let (refusal, ..) = press(&mut fx, &reference).await;
            assert_eq!(refusal.as_deref(), HELD, "{reference}");
        }
    }
}

/// How many password boxes the limit counts.
fn counted(fx: &Fixture) -> usize {
    let refs = &fx.runtime.task.as_ref().unwrap().refs;
    let hidden = |owned: &Owned| owned.record.protection == Some(Protection::Hidden);
    by_box(refs.iter().filter(|(_, owned)| hidden(owned)).collect()).1
}

/// The limit is one of boxes. However the window changes and however often a box is looked at, it is
/// one box, and the key goes when it does not hold the keyboard.
#[tokio::test]
async fn one_password_box_never_uses_up_the_limit() {
    let looks = MAX_PASSWORDS_ASKED + 1;
    let mut fx = Fixture::new(Platform::LinuxX11);
    // A status line and a title that are never the same twice, and a list that grows above the box.
    for look in 1..=looks {
        let mut seen: Value =
            serde_json::from_str(&boxes(&format!("s{look}"), "w1", &[4], &[], "")).unwrap();
        let children = seen["data"]["tree"]["children"].as_array_mut().unwrap();
        children[0]["value"] = json!(format!("{look} rows"));
        let row = json!({"role":"row","children":[{"role":"cell","name":"a row"}]});
        children.splice(0..0, vec![row; look]);
        let title = json!(format!("Accounts ({look})"));
        seen["data"]["window"]["title"] = title.clone();
        seen["data"]["tree"]["name"] = title;
        fx.set("snapshot", &seen.to_string());
        fx.observe("TextEdit").await;
    }
    assert_eq!(counted(&fx), 1);
    let (_, asked, went) = press(&mut fx, "@s9:e999").await;
    assert!(went);
    let newest_first: Vec<String> = (1..=looks).rev().map(|n| format!("@s{n}:e4")).collect();
    let first = asked_before(&newest_first);
    assert_eq!(asked, in_turn(first, &newest_first[..MAX_PASSWORDS_ASKED]));
    let (refusal, ..) = press(&mut fx, &newest_first[0]).await;
    assert_eq!(refusal.as_deref(), HELD);
}

/// A look that goes less deep and one below an element see the box that the whole window showed. A
/// search does not say which window it looked in, so what it finds is one box more, once.
#[tokio::test]
async fn a_part_of_the_window_and_a_second_search_add_no_password_box() {
    let mut fx = Fixture::new(Platform::MacOs);
    let group = |look: &str| {
        let password = json!({"role":"textfield","name":"Password 4","states":["secure"],
            "ref_id":format!("@{look}:e4")});
        json!({"role":"group","name":"Server","ref_id":format!("@{look}:e3"),"children":[password]})
    };
    let seen = |tree: Value| {
        let data = json!({"app":"TextEdit","complete":true,
            "window":{"id":"w1","title":"Accounts"},"tree":tree});
        envelope("snapshot", data)
    };
    for round in 1..=3 {
        let (whole, less, below) = (
            format!("sw{round}"),
            format!("sm{round}"),
            format!("sr{round}"),
        );
        let window = |look: &str| {
            let status = json!({"role":"statictext","value":format!("{look} rows")});
            json!({"role":"window","name":"Accounts","children":[status, group(look)]})
        };
        for (tree, part) in [
            (window(&whole), json!({"app":"TextEdit"})),
            (window(&less), json!({"app":"TextEdit","max_depth":3})),
            (
                group(&below),
                json!({"app":"TextEdit","root":format!("@{less}:e3")}),
            ),
        ] {
            fx.set("snapshot", &seen(tree));
            let read = fx.call("get_app_state", part, Grant::Observe).await;
            assert_ne!(read.unwrap().is_error, Some(true));
        }
        assert_eq!(counted(&fx), if round == 1 { 1 } else { 2 }, "{round}");
        let query = json!({"app":"TextEdit","name":"Password 4"});
        search(&mut fx, &format!("sf{round}"), query).await;
        assert_eq!(counted(&fx), 2, "{round}");
    }
    let (_, asked, went) = press(&mut fx, "@s9:e999").await;
    assert!(went);
    assert_eq!(asked[..2], ["@sf3:e4", "@sr3:e4"]);
    for reference in ["@sf3:e4", "@sr3:e4", "@sw1:e4"] {
        let (refusal, ..) = press(&mut fx, reference).await;
        assert_eq!(refusal.as_deref(), HELD, "{reference}");
    }
}

/// A newer look stands for an older one only when the engine can read it: with references that it
/// did not prove, or that it can no longer find, the older ones are asked about.
#[tokio::test]
async fn an_older_look_speaks_for_a_password_box_that_the_newer_one_cannot_reach() {
    let nobody = "@s9:e999";
    // With as many boxes as fit there is no room for a second reference to each.
    let many: Vec<usize> = (1..=MAX_PASSWORDS_ASKED).collect();
    for (platform, passwords) in [
        (Platform::Windows, vec![4]),
        (Platform::LinuxX11, vec![4]),
        (Platform::LinuxX11, many),
    ] {
        let last = *passwords.last().unwrap();
        let mut fx = Fixture::new(platform);
        fx.set("snapshot", &boxes("s1", "w1", &passwords, &[], "Ready"));
        fx.observe("TextEdit").await;
        let again = boxes("s2", "w1", &passwords, &[], "Ready");
        fx.set("snapshot", &unproven(&again));
        fx.observe("TextEdit").await;
        fx.engine_file(
            "unread",
            &numbered("s2", passwords.iter().copied()).join("\n"),
        );
        let (refusal, ..) = press(&mut fx, &format!("@s1:e{last}")).await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?} {last}");
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went);
        let proven = numbered("s1", passwords.iter().copied());
        let all = [proven.clone(), numbered("s2", passwords)].concat();
        assert_eq!(asked, in_turn(asked_before(&all), &proven));
    }

    // The newer look was proven, and its box is gone when the key comes.
    let mut fx = Fixture::new(Platform::MacOs);
    for look in ["s1", "s2"] {
        fx.set("snapshot", &boxes(look, "w1", &[4], &[], "Ready"));
        fx.observe("TextEdit").await;
    }
    fx.engine_file("unread", "@s2:e4");
    let (refusal, asked, _) = press(&mut fx, "@s1:e4").await;
    assert_eq!(refusal.as_deref(), HELD);
    assert_eq!(asked, ["@s2:e4", "@s1:e4"]);
}

/// One password box, 33 looks at it that the engine proved and can no longer read, and one that it
/// did not prove and still reads. The proven ones alone are more than are asked about, so the last
/// one is found only because 1.96.0 asked about it.
#[tokio::test]
async fn looks_that_no_longer_read_do_not_crowd_out_one_that_was_asked_about_before() {
    for platform in [Platform::Windows, Platform::LinuxX11] {
        let mut fx = Fixture::new(platform);
        let looks = MAX_PASSWORDS_ASKED + 1;
        for look in 1..=looks {
            let look = format!("s{look}");
            fx.set("snapshot", &boxes(&look, "w1", &[4], &[], "Ready"));
            fx.observe("TextEdit").await;
        }
        let last = unproven(&boxes("s0", "w1", &[4], &[], "Ready"));
        fx.set("snapshot", &last);
        fx.observe("TextEdit").await;
        let gone: Vec<String> = (1..=looks).map(|look| format!("@s{look}:e4")).collect();
        fx.engine_file("unread", &gone.join("\n"));
        let (refusal, ..) = press(&mut fx, "@s0:e4").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");
    }
}

/// Record a look as if the engine had just answered it.
fn record(fx: &mut Fixture, look: &str) {
    let mut target = fx.runtime.task().observed["textedit"].clone();
    let look: Value = serde_json::from_str(look).unwrap();
    let show = Show {
        limit: render::DEFAULT_TEXT_LIMIT,
        actionable: true,
    };
    let runtime = &mut fx.runtime;
    runtime.record_snapshot(&mut target, &look["data"], show, Extent::Window);
}

/// Random looks at two windows, of which some are not proven and some no longer read: every
/// reference that 1.96.0 asked about is asked about, and so is the newest one of each box.
#[tokio::test]
async fn every_reference_that_was_asked_about_before_a_key_still_is() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    for round in 0..8 {
        let mut fx = Fixture::new([Platform::Windows, Platform::LinuxX11][round % 2]);
        fx.observe("TextEdit").await;
        let mut passwords = numbered("s1", [2]);
        let mut newest: HashMap<(&str, usize), (bool, String)> = HashMap::new();
        for _ in 0..=random(40) {
            let look = format!("s{:x}", random(u64::MAX));
            let window = ["w1", "w2"][random(2) as usize];
            let hidden: Vec<usize> = (1..=12).filter(|_| random(3) == 0).collect();
            let shown: Vec<usize> = (13..=16).filter(|_| random(3) == 0).collect();
            let status = ["Ready", "Saved"][random(2) as usize];
            let mut seen = boxes(&look, window, &hidden, &shown, status);
            let proven = random(4) > 0;
            if !proven {
                seen = unproven(&seen);
            }
            record(&mut fx, &seen);
            for number in hidden {
                let reference = format!("@{look}:e{number}");
                passwords.push(reference.clone());
                let known = newest.entry((window, number)).or_default();
                if proven || !known.0 {
                    *known = (proven, reference);
                }
            }
        }
        let (gone, read): (Vec<String>, Vec<String>) =
            passwords.iter().cloned().partition(|_| random(2) == 0);
        fx.engine_file("unread", &gone.join("\n"));
        let (_, asked, went) = press(&mut fx, "@s9:e999").await;
        assert!(went, "{round}");
        let before = asked_before(&passwords);
        for reference in before
            .iter()
            .chain(newest.values().map(|(_, newest)| newest))
        {
            let times = asked.iter().filter(|asked| *asked == reference).count();
            assert_eq!(times, 1, "{round}: {reference} of {passwords:?}, {asked:?}");
        }
        if let Some(reference) = before.iter().rfind(|reference| read.contains(reference)) {
            let (refusal, ..) = press(&mut fx, reference).await;
            assert_eq!(refusal.as_deref(), HELD, "{round}: {reference}");
        }
    }
}

/// An app with a password box at each of `passwords`, seen once, where every read takes 16 seconds:
/// two of them take longer than the time limit of a key.
async fn slow_app(platform: Platform, passwords: &[usize]) -> Fixture {
    let mut fx = Fixture::new(platform);
    fx.set("snapshot", &boxes("s1", "w1", passwords, &[], "Ready"));
    fx.observe("TextEdit").await;
    fx.engine_file("takes", "16");
    fx
}

/// All the questions before one key have one time limit. When it is over before every reference that
/// has to be asked about was, no key goes. After that the key goes without the other questions.
#[tokio::test]
async fn a_key_waits_a_limited_time_and_is_not_sent_unchecked() {
    let nobody = "@s9:e999";
    let slow = Some(guard::SLOW_CHECK_REFUSAL);
    for platform in [Platform::MacOs, Platform::Windows] {
        // There is no time left to ask about the third box.
        let mut fx = slow_app(platform, &[4, 5, 6]).await;
        for focused in [nobody, "@s1:e6"] {
            let (refusal, asked, _) = press(&mut fx, focused).await;
            assert_eq!(refusal.as_deref(), slow, "{platform:?}");
            assert_eq!(asked, ["@s1:e4", "@s1:e5"]);
        }

        // The second read is the last one needed. Without an answer it may have been cut off.
        let mut fx = slow_app(platform, &[4, 5]).await;
        fx.engine_file("unread", "@s1:e5");
        let (refusal, asked, _) = press(&mut fx, nobody).await;
        assert_eq!(refusal.as_deref(), slow, "{platform:?}");
        assert_eq!(asked, ["@s1:e4", "@s1:e5"]);
        // An answer counts, however late it comes.
        fx.engine_file("unread", "");
        let (refusal, ..) = press(&mut fx, "@s1:e5").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went, "{platform:?}");
        assert_eq!(asked, ["@s1:e4", "@s1:e5"]);

        // A second look, in which the window reads differently. macOS has to ask about the newest
        // one, and the others about both.
        record(&mut fx, &boxes("s2", "w1", &[4, 5], &[1], "Saved"));
        let (refusal, asked, went) = press(&mut fx, nobody).await;
        if platform == Platform::MacOs {
            assert!(went);
            assert_eq!(asked, ["@s2:e4", "@s2:e5"]);
        } else {
            assert_eq!(refusal.as_deref(), slow);
            assert_eq!(asked, ["@s1:e4", "@s1:e5"]);
        }
        fx.engine_file("takes", "0");
        let (_, asked, went) = press(&mut fx, nobody).await;
        assert!(went);
        assert_eq!(asked.len(), 5, "{asked:?}");
    }
}

/// A box that was asked about in time and could not be read does not stop the key when a later read
/// takes the rest of the time.
#[tokio::test]
async fn a_key_goes_when_the_last_question_it_needs_takes_the_time() {
    let mut fx = slow_app(Platform::Windows, &[4]).await;
    record(&mut fx, &boxes("s0", "w1", &[4], &[], "Ready"));
    fx.engine_file("unread", "@s0:e4");
    let (_, asked, went) = press(&mut fx, "@s9:e999").await;
    assert!(went);
    assert_eq!(asked, ["@s0:e4", "@s1:e4"]);
}

/// A read that never ends is cut off by the time limit of the key, not by its own, which is longer.
#[tokio::test]
async fn a_read_that_hangs_does_not_hold_up_a_key() {
    let mut fx = slow_app(Platform::Windows, &[4, 5, 6]).await;
    fx.engine_file("takes", "14");
    fx.engine_file("hangs", "@s1:e6");
    let (refusal, asked, _) = press(&mut fx, "@s1:e6").await;
    assert_eq!(refusal.as_deref(), Some(guard::SLOW_CHECK_REFUSAL));
    assert_eq!(asked, ["@s1:e4", "@s1:e5", "@s1:e6"]);
    // The first two leave it 2 seconds, and the runner gives every command 5 more.
    assert!(
        fx.took < KEY_CHECK + 2 * runner::OUTER_GRACE,
        "{:?}",
        fx.took
    );
}

/// A password box inside another protected field is not listed, but it can hold the keyboard.
#[tokio::test]
async fn a_password_box_inside_another_protected_field_is_asked_about() {
    for platform in [Platform::MacOs, Platform::Windows, Platform::LinuxX11] {
        let mut fx = Fixture::new(platform);
        let inner = json!({"role":"textfield","ref_id":"@s1:e2","states":["secure"]});
        let outer = json!({"role":"combobox","name":"Password","ref_id":"@s1:e1",
            "children":[{"role":"group","children":[inner]}]});
        let tree = json!({"role":"window","name":"Accounts","children":[outer]});
        let seen = json!({"app":"TextEdit","complete":true,"snapshot_id":"s1",
            "window":{"id":"w1","title":"Accounts"},"tree":tree});
        fx.set("snapshot", &envelope("snapshot", seen));
        let read = fx
            .call("get_app_state", json!({"app":"TextEdit"}), Grant::Observe)
            .await;
        assert!(!text(&read.unwrap()).contains("@s1:e2"));
        let (refusal, asked, _) = press(&mut fx, "@s1:e2").await;
        assert_eq!(refusal.as_deref(), HELD, "{platform:?}");
        assert_eq!(asked, ["@s1:e2"]);
        let (_, asked, went) = press(&mut fx, "@s9:e999").await;
        assert!(went);
        assert_eq!(asked, ["@s1:e2", "@s1:e1"]);
    }
}

#[tokio::test]
async fn terminals_accept_looks_and_clicks_but_never_keys_text_or_drops() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("Terminal").await;
    for (tool, arguments) in [
        ("type_text", json!({"ref":"@s1:e3","text":"rm -rf ~"})),
        ("set_value", json!({"ref":"@s1:e3","value":"x"})),
        ("press_key", json!({"app":"Terminal","key":"return"})),
        ("drag", json!({"from_ref":"@s1:e1","to_ref":"@s1:e3"})),
    ] {
        assert_eq!(
            refused(fx.call(tool, arguments, Grant::Act).await),
            guard::TERMINAL_REFUSAL,
            "{tool}"
        );
    }
    assert!(fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .is_ok());
}

#[tokio::test]
async fn privacy_settings_can_be_read_but_not_changed() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("System Settings").await;
    assert_eq!(
        refused(fx.call("click", json!({"ref":"@s1:e1"}), Grant::Act).await),
        guard::PRIVACY_SETTINGS_REFUSAL
    );
    assert!(fx
        .call(
            "perform_secondary_action",
            json!({"ref":"@s1:e1","action":"expand"}),
            Grant::Act
        )
        .await
        .is_ok());
    // Another pane of the same app is not refused.
    fx.set(
        "list-windows",
        &envelope(
            "list-windows",
            json!([window(
                "ws",
                400,
                "System Settings",
                "Appearance",
                (20.0, 20.0, 600.0, 400.0)
            )]),
        ),
    );
    assert!(fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .is_ok());
}

#[tokio::test]
async fn coordinates_follow_the_latest_screenshot_and_refuse_a_moved_window() {
    let mut fx = Fixture::new(Platform::MacOs);
    let before = refused(
        fx.call("click", json!({"app":"TextEdit","x":10,"y":10}), Grant::Act)
            .await,
    );
    assert!(before.contains("computer_use_stale_state"), "{before}");
    let state = fx
        .call(
            "get_app_state",
            json!({"app":"TextEdit","screenshot":true}),
            Grant::Observe,
        )
        .await
        .unwrap();
    let image = state
        .content
        .iter()
        .find_map(|c| c.as_image())
        .expect("a screenshot");
    assert_eq!(image.mime_type, "image/png");
    // The 2000 by 1000 capture is scaled to a long side of 1568.
    let shots: Vec<_> = std::fs::read_dir(fx.dir.path().join("runs"))
        .unwrap()
        .collect();
    assert_eq!(shots.len(), 1, "one chat folder");
    fx.clear_calls();
    let clicked = fx
        .call(
            "click",
            json!({"app":"TextEdit","x":784,"y":392}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert!(text(&clicked).starts_with("Clicked at that point."));
    let calls = fx.calls();
    let click = calls
        .iter()
        .find(|call| call.starts_with("mouse-click"))
        .unwrap();
    // Pixel (784, 392) of a 1568 by 784 image of a 1000 by 500 point window at (100, 50).
    assert_eq!(
        click,
        "mouse-click --headed --session=task-1 --xy=600,300 --button=left --count=1"
    );
    let outside = refused(
        fx.call(
            "click",
            json!({"app":"TextEdit","x":1600,"y":10}),
            Grant::Act,
        )
        .await,
    );
    assert!(outside.contains("outside the latest screenshot"));
    fx.set(
        "list-windows",
        &envelope(
            "list-windows",
            json!([window(
                "w1",
                100,
                "TextEdit",
                "Untitled",
                (300.0, 50.0, 1000.0, 500.0)
            )]),
        ),
    );
    let moved = refused(
        fx.call("click", json!({"app":"TextEdit","x":10,"y":10}), Grant::Act)
            .await,
    );
    assert!(moved.contains("the window moved"), "{moved}");
}

#[tokio::test]
async fn a_display_capture_is_refused_while_a_biorouter_window_is_on_it() {
    let mut fx = Fixture::new(Platform::MacOs);
    let covered = refused(
        fx.call("screen_capture", json!({"display":0}), Grant::Observe)
            .await,
    );
    assert!(covered.contains("a Biorouter window is on that display"));
    let side = fx
        .call("screen_capture", json!({"display":1}), Grant::Observe)
        .await
        .unwrap();
    assert!(side.content.iter().any(|c| c.as_image().is_some()));
    assert!(fx
        .calls()
        .iter()
        .any(|call| call.starts_with("screenshot --session=task-1 --screen=1 -- ")));
    let missing = refused(
        fx.call("screen_capture", json!({"display":5}), Grant::Observe)
            .await,
    );
    assert!(missing.contains("computer_use_display_not_found"));
}

fn set_windows(fx: &Fixture, list: Value) {
    fx.set("list-windows", &envelope("list-windows", list));
}

/// AD-12: every other observation refuses system security prompts and password stores, so a
/// display screenshot is refused while one of their windows is on that display, as it is for a
/// Biorouter window. A prompt that reports no bounds counts for every display.
#[tokio::test]
async fn a_display_capture_is_refused_while_a_security_prompt_or_password_store_is_on_it() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.set(
        "list-apps",
        &envelope(
            "list-apps",
            json!({"apps":[
                {"name":"TextEdit","bundle_id":"com.apple.TextEdit","pid":100},
                {"name":"Biorouter","bundle_id":"com.electron.biorouter","pid":200},
                {"name":"SecurityAgent","bundle_id":"com.apple.SecurityAgent","pid":500},
                {"name":"Passwords","bundle_id":"com.apple.Passwords","pid":700}
            ]}),
        ),
    );
    // A password prompt on the side display; nothing of Biorouter's anywhere.
    set_windows(
        &fx,
        json!([
            window(
                "w1",
                100,
                "TextEdit",
                "Untitled",
                (100.0, 50.0, 1000.0, 500.0)
            ),
            window(
                "wa",
                500,
                "SecurityAgent",
                "",
                (1500.0, 100.0, 400.0, 200.0)
            )
        ]),
    );
    let main = fx
        .call("screen_capture", json!({"display":0}), Grant::Observe)
        .await
        .unwrap();
    assert!(main.content.iter().any(|c| c.as_image().is_some()));
    let prompt = refused(
        fx.call("screen_capture", json!({"display":1}), Grant::Observe)
            .await,
    );
    assert!(
        prompt.contains("a system security prompt or password window is on that display"),
        "{prompt}"
    );
    // A password store's window on the main display.
    set_windows(
        &fx,
        json!([window(
            "wp",
            700,
            "Passwords",
            "Passwords",
            (200.0, 200.0, 600.0, 400.0)
        )]),
    );
    let store = refused(
        fx.call("screen_capture", json!({"display":0}), Grant::Observe)
            .await,
    );
    assert!(
        store.contains("password window is on that display"),
        "{store}"
    );
    // Known by the window's own app name when the app list lacks it, and with no bounds it
    // counts on every display.
    set_windows(
        &fx,
        json!([
            {"id":"wk","pid":900,"app_name":"Keychain Access","title":"","visible":true,"minimized":false}
        ]),
    );
    for display in [0, 1] {
        let anywhere = refused(
            fx.call(
                "screen_capture",
                json!({ "display": display }),
                Grant::Observe,
            )
            .await,
        );
        assert!(anywhere.contains("password window"), "{anywhere}");
    }
    // A minimized prompt shows nothing.
    set_windows(
        &fx,
        json!([{"id":"wa","pid":500,"app_name":"SecurityAgent","title":"","visible":true,
        "minimized":true,"bounds":{"x":1500.0,"y":100.0,"width":400.0,"height":200.0}}]),
    );
    let side = fx
        .call("screen_capture", json!({"display":1}), Grant::Observe)
        .await
        .unwrap();
    assert!(side.content.iter().any(|c| c.as_image().is_some()));
}

#[tokio::test]
async fn drag_runs_one_headed_gesture_and_reports_an_unaccepted_drop() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("TextEdit").await;
    fx.set(
        "drag",
        &envelope("drag", json!({"action":"drag","disposition":{"delivery":"delivered_unverified","retry":"unsafe"},
                                 "steps":[{"label":"pointer_drag","outcome":"succeeded","mechanism":"physical_synthetic"}]})),
    );
    fx.clear_calls();
    let dragged = fx
        .call(
            "drag",
            json!({"from_ref":"@s1:e1","to_ref":"@s1:e3"}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert!(text(&dragged)
        .contains("Dragged and dropped. Observe the destination before saying it worked"));
    assert!(text(&dragged).contains("Delivered, but not verified"));
    assert_eq!(
        fx.calls(),
        ["drag --headed --session=task-1 --from=@s1:e1 --to=@s1:e3 --timeout-ms=15000"]
    );
    fx.set(
        "drag",
        &json!({"version":"2.6","ok":false,"command":"drag","error":{"code":"TIMEOUT","message":"wait timed out","details":{"kind":"wait_timeout"},"disposition":{"delivery":"delivered_unverified","retry":"unsafe"}}}).to_string(),
    );
    let unaccepted = fx
        .call(
            "drag",
            json!({"from_ref":"@s1:e1","to_ref":"@s1:e3","verify":"textfield:Report"}),
            Grant::Act,
        )
        .await
        .unwrap();
    assert_eq!(unaccepted.is_error, Some(true));
    assert!(text(&unaccepted).contains("did not appear at the destination within 10 seconds"));
    // The failed verification makes the next action observe first.
    let stale = refused(fx.call("click", json!({"ref":"@s1:e1"}), Grant::Act).await);
    assert!(stale.contains("computer_use_stale_reference"));
}

#[tokio::test]
async fn an_uncertain_outcome_forgets_the_app_until_it_is_observed_again() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("TextEdit").await;
    fx.set(
        "click",
        &json!({"version":"2.6","ok":false,"command":"click","error":{"code":"ACTION_FAILED","message":"the app stopped answering","suggestion":"Retry with --headed","disposition":{"delivery":"delivery_uncertain","retry":"unsafe"}}}).to_string(),
    );
    let uncertain = fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .unwrap();
    assert_eq!(uncertain.is_error, Some(true));
    let words = text(&uncertain);
    assert!(words.contains("do not repeat it"), "{words}");
    assert!(!words.to_lowercase().contains("headed"));
    let stale = refused(fx.call("click", json!({"ref":"@s1:e1"}), Grant::Act).await);
    assert!(stale.contains("computer_use_stale_reference"));
    let keys = refused(
        fx.call(
            "press_key",
            json!({"app":"TextEdit","key":"return"}),
            Grant::Act,
        )
        .await,
    );
    assert!(keys.contains("computer_use_stale_state"));
    fx.observe("TextEdit").await;
    assert!(fx
        .call(
            "press_key",
            json!({"app":"TextEdit","key":"cmd+s"}),
            Grant::Act
        )
        .await
        .is_ok());
    assert!(fx
        .calls()
        .iter()
        .any(|call| call == "press --session=task-1 --app=TextEdit -- cmd+s"));
}

#[tokio::test]
async fn the_task_folder_is_private_and_goes_with_the_task() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.observe("TextEdit").await;
    let home = PathBuf::from(
        std::fs::read_to_string(fx.engine().join("home"))
            .unwrap()
            .trim(),
    );
    assert!(home.starts_with(fx.dir.path().join("runs")));
    assert!(home.ends_with("task-1"));
    let mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    assert_eq!(
        std::fs::read_to_string(home.join("owner")).unwrap(),
        std::process::id().to_string()
    );
    fx.observe("Finder").await;
    fx.call_in("chat", "task-2", "list_apps", json!({}), Grant::Observe)
        .await
        .unwrap();
    assert!(
        !home.exists(),
        "a new generation deletes the old task's folder"
    );
}

/// Stop sends `SIGTERM` first, so the engine's release guard runs, then the call ends cancelled
/// and the task folder goes. The grace is raised for this test: with the production 1 s, a loaded
/// full run (2 of the 4 logged on 2026-11-20) killed the stand-in shell before its trap wrote
/// `released`. Most of that was the stand-in's own loop, a bare `sleep 1` that held the trap for
/// up to the whole grace; it now waits with `sleep 1 & wait $!`, which a trapped signal ends at
/// once, and the raised grace stays for a shell slow to start on a loaded machine. The runner
/// waits for the engine to exit before the call returns, so the file exists by then or never
/// will, and polling for it afterwards could not help. The 1 s grace itself, and the `SIGKILL`
/// after it, are `runner`'s own test.
#[tokio::test]
async fn stop_ends_the_running_command_and_deletes_the_task_folder() {
    struct Grace;
    impl Drop for Grace {
        fn drop(&mut self) {
            runner::TEST_RELEASE_GRACE.with(|grace| grace.set(None));
        }
    }
    // A current thread runtime: the runner reads the grace on this thread.
    runner::TEST_RELEASE_GRACE.with(|grace| grace.set(Some(Duration::from_secs(20))));
    let _grace = Grace;
    let fx = Fixture::new(Platform::MacOs);
    let engine = fx.engine();
    let runtime = Arc::new(tokio::sync::Mutex::new(fx.runtime));
    let chat = uuid::Uuid::new_v4().to_string();
    {
        let mut session = runtime.lock().await;
        session
            .call(
                &chat,
                "task-1",
                "get_app_state",
                json!({"app":"TextEdit"}),
                Grant::Act,
                CancellationToken::new(),
            )
            .await
            .unwrap();
    }
    let home = PathBuf::from(std::fs::read_to_string(engine.join("home")).unwrap().trim());
    std::fs::write(engine.join("block-drag"), "").unwrap();
    let token = CancellationToken::new();
    register_session(&chat, "task-1", &runtime, token.clone());
    let running = {
        let runtime = runtime.clone();
        let chat = chat.clone();
        tokio::spawn(async move {
            let mut session = runtime.lock().await;
            session
                .call(
                    &chat,
                    "task-1",
                    "drag",
                    json!({"from_ref":"@s1:e1","to_ref":"@s1:e3"}),
                    Grant::Act,
                    token,
                )
                .await
        })
    };
    for _ in 0..6000 {
        if engine.join("blocked.pid").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        engine.join("blocked.pid").exists(),
        "the drag never started"
    );
    stop_session(&chat, "old-task").await;
    assert!(
        !running.is_finished(),
        "Stop of another generation leaves this one running"
    );
    stop_session(&chat, "task-1").await;
    let error = running.await.unwrap().unwrap_err();
    assert!(
        error.message.contains("computer_use_cancelled"),
        "{}",
        error.message
    );
    assert_eq!(
        std::fs::read_to_string(engine.join("released"))
            .unwrap()
            .trim(),
        "released",
        "SIGTERM reached the engine first, so its release guard ran"
    );
    assert!(!home.exists(), "Stop deletes the task folder");
    assert!(runtime.lock().await.task.is_none());
}

#[tokio::test]
async fn engine_errors_carry_biorouters_advice_and_the_disposition() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.set(
        "snapshot",
        &json!({"version":"2.6","ok":false,"command":"snapshot","error":{"code":"PERM_DENIED","message":"Accessibility permission is not granted","suggestion":"Run agent-desktop permissions --request","disposition":{"delivery":"not_delivered","retry":"safe"}}}).to_string(),
    );
    let denied = fx
        .call("get_app_state", json!({"app":"TextEdit"}), Grant::Observe)
        .await
        .unwrap();
    assert_eq!(denied.is_error, Some(true));
    let words = text(&denied);
    assert!(words.starts_with("PERM_DENIED: Accessibility permission is not granted."));
    assert!(words.contains("allow Biorouter Copilot in System Settings"));
    assert!(!words.contains("agent-desktop"));
}

#[tokio::test]
async fn wayland_and_linux_rules_apply_before_anything_runs() {
    let mut fx = Fixture::new(Platform::LinuxWayland);
    fx.observe("TextEdit").await;
    fx.clear_calls();
    let drag = refused(
        fx.call(
            "drag",
            json!({"from_ref":"@s1:e1","to_ref":"@s1:e3"}),
            Grant::Act,
        )
        .await,
    );
    assert_eq!(drag, plan::UNSUPPORTED);
    assert!(!fx.calls().iter().any(|call| call.starts_with("drag")));
    let mut linux = Fixture::new(Platform::LinuxX11);
    let open = refused(
        linux
            .call(
                "open_app",
                json!({"app":"definitely-not-installed-app-0x1"}),
                Grant::Act,
            )
            .await,
    );
    assert!(open.contains("desktop entry"), "{open}");
    assert!(!linux.calls().iter().any(|call| call.starts_with("launch")));
}

#[tokio::test]
async fn open_app_launches_by_name_and_releases_nothing_but_the_app() {
    let mut fx = Fixture::new(Platform::MacOs);
    fx.set(
        "launch",
        &envelope(
            "launch",
            json!({"app":"Notes","pid":700,"window":{"id":"wn","title":"Notes"}}),
        ),
    );
    let opened = fx
        .call("open_app", json!({"app":"Notes"}), Grant::Act)
        .await
        .unwrap();
    assert!(text(&opened).contains("Opened and brought forward"));
    assert!(fx
        .calls()
        .iter()
        .any(|call| call == "launch --session=task-1 --activate --timeout=30000 -- Notes"));
    fx.set(
        "launch",
        &envelope("launch", json!({"app":"Sneaky","pid":200})),
    );
    assert_eq!(
        refused(
            fx.call("open_app", json!({"app":"Sneaky"}), Grant::Act)
                .await
        ),
        guard::BIOROUTER_REFUSAL,
        "an app that turns out to be Biorouter is not reported as opened"
    );
}

#[tokio::test]
async fn wait_for_reads_a_snapshot_or_waits_on_text() {
    let mut fx = Fixture::new(Platform::MacOs);
    let appeared = fx
        .call(
            "wait_for",
            json!({"app":"TextEdit","element":"button:Save","ms":2000}),
            Grant::Observe,
        )
        .await
        .unwrap();
    assert!(text(&appeared).starts_with("It appeared."));
    let snapshot = fx
        .calls()
        .into_iter()
        .find(|call| call.starts_with("snapshot"))
        .unwrap();
    assert!(
        snapshot.contains("--wait-for=button:Save --wait-timeout=2000"),
        "{snapshot}"
    );
    // The snapshot's references are usable afterwards.
    assert!(fx
        .call("click", json!({"ref":"@s1:e1"}), Grant::Act)
        .await
        .is_ok());
    let waited = fx
        .call(
            "wait_for",
            json!({"app":"TextEdit","text":"Saved"}),
            Grant::Observe,
        )
        .await
        .unwrap();
    assert_eq!(text(&waited), "The text appeared.");
    assert!(fx.calls().iter().any(|call| call
        .starts_with("wait --session=task-1 --text=Saved --app=TextEdit --timeout=10000")));
    let two = refused(
        fx.call(
            "wait_for",
            json!({"app":"TextEdit","text":"a","window_title":"b"}),
            Grant::Observe,
        )
        .await,
    );
    assert!(two.contains("Give one of"));
}

#[test]
fn the_probe_bound_exceeds_the_bound_of_the_command_it_supervises() {
    assert!(PROBE_BOUND > plan::OBSERVE + runner::OUTER_GRACE + Duration::from_secs(5));
}

#[test]
fn version_floors_compare_numerically() {
    assert!(version_at_least("2.52.0-1ubuntu1", ATSPI_MINIMUM));
    assert!(version_at_least("2.54.1", ATSPI_MINIMUM));
    assert!(!version_at_least("2.44.0-3", ATSPI_MINIMUM));
    assert!(!version_at_least("2.46.0", ATSPI_MINIMUM));
    assert!(!version_at_least("", ATSPI_MINIMUM));
}

/// What a person is shown to allow on macOS is the app System Settings lists, not the engine
/// inside it; an executable outside any bundle has none.
#[test]
fn the_app_bundle_is_the_app_around_the_executable() {
    assert_eq!(
        app_bundle_of(Path::new(
            "/Applications/Biorouter.app/Contents/Resources/computer-use/darwin-arm64/Biorouter Copilot.app/Contents/MacOS/engine"
        )),
        Some(PathBuf::from(
            "/Applications/Biorouter.app/Contents/Resources/computer-use/darwin-arm64/Biorouter Copilot.app"
        ))
    );
    assert_eq!(
        app_bundle_of(Path::new("/usr/lib/biorouter/computer-use/engine")),
        None
    );
    assert_eq!(
        app_bundle_of(Path::new("/x/Copilot/Contents/MacOS/engine")),
        None
    );
    assert_eq!(app_bundle_of(Path::new("engine")), None);
}

#[tokio::test]
async fn stop_of_an_idle_task_deletes_its_folder_and_leaves_a_newer_generation_alone() {
    let fx = Fixture::new(Platform::MacOs);
    let engine = fx.engine();
    let runtime = Arc::new(tokio::sync::Mutex::new(fx.runtime));
    let chat = uuid::Uuid::new_v4().to_string();
    for _ in 0..3 {
        let token = CancellationToken::new();
        register_session(&chat, "task-1", &runtime, token.clone());
        let mut session = runtime.lock().await;
        session
            .call(
                &chat,
                "task-1",
                "list_apps",
                json!({}),
                Grant::Observe,
                token,
            )
            .await
            .unwrap();
    }
    let registered = SESSION_RUNTIMES
        .lock()
        .unwrap()
        .get(&chat)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        registered, 1,
        "one registration per runtime, however many calls"
    );
    let home = PathBuf::from(std::fs::read_to_string(engine.join("home")).unwrap().trim());
    assert!(home.exists());
    stop_session(&chat, "task-0").await;
    assert!(
        home.exists(),
        "Stop of another generation leaves this task alone"
    );
    stop_session(&chat, "task-1").await;
    assert!(!home.exists(), "Stop deletes an idle task's folder");
}
