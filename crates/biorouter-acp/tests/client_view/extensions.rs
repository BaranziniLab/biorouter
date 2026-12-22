//! Which extensions a chat has, across restarts and idle time. Each one is a real program that
//! writes down when it starts and stops.

use super::*;
use biorouter::agents::ExtensionConfig;
use biorouter::config::ExtensionEntry;
use std::path::Path;

/// An MCP server with one tool, `ping`. It ends when its input does, as a server should.
const SERVER: &str = r#"
name=$1
echo "$name started" >> "$2"
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) result='{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"invented","version":"1"}}' ;;
    *'"method":"tools/list"'*) result='{"tools":[{"name":"ping","description":"Answer","inputSchema":{"type":"object","properties":{}}}]}' ;;
    *'"method":"tools/call"'*) result='{"content":[{"type":"text","text":"pong from '$name'"}]}' ;;
    *) continue ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
echo "$name stopped" >> "$2"
"#;

/// A person's Biorouter: a folder to work in, a data folder that outlives the server, and a log.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["work", "data"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        std::fs::write(dir.path().join("server.sh"), SERVER).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    /// `/bin/sh` with these runs the server as a child of its own, the way `uv run` and `npx` do.
    fn args(&self, name: &str) -> Vec<String> {
        let show = |path: PathBuf| path.to_str().unwrap().to_owned();
        vec![
            "-c".to_owned(),
            "sh \"$0\" \"$1\" \"$2\"; exit 0".to_owned(),
            show(self.path("server.sh")),
            name.to_owned(),
            show(self.path("log")),
        ]
    }

    /// The same server as an ACP client passes it.
    fn client_server(&self, name: &str) -> Value {
        json!({"name": name, "command": "/bin/sh", "args": self.args(name), "env": []})
    }

    fn extension(&self, name: &str) -> ExtensionConfig {
        extension(name, "/bin/sh", self.args(name))
    }

    async fn agent(
        &self,
        provider: Arc<Scripted>,
        extensions: Vec<ExtensionConfig>,
    ) -> BioRouterAcpAgent {
        BioRouterAcpAgent::with_config(BioRouterAcpConfig {
            provider,
            builtins: vec![],
            work_dir: self.path("work"),
            data_dir: self.path("data"),
            config_dir: self.path("data"),
            biorouter_mode: BioRouterMode::Auto,
            extensions,
        })
        .await
        .unwrap()
    }

    fn connect(&self, agent: BioRouterAcpAgent) -> Client {
        Client::connect(Arc::new(agent), self.path("work"), vec![])
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("log")).unwrap_or_default()
    }

    async fn logged(&self, line: &str, times: usize) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while self.log().matches(line).count() < times {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {times} of {line:?} in:\n{}", self.log()));
    }
}

fn extension(name: &str, cmd: &str, args: Vec<String>) -> ExtensionConfig {
    ExtensionConfig::Stdio {
        name: name.into(),
        description: String::new(),
        cmd: cmd.into(),
        args,
        envs: Default::default(),
        env_keys: vec![],
        timeout: Some(30),
        bundled: None,
        available_tools: vec![],
    }
}

/// The capability a chat switches its extensions with.
fn manager() -> ExtensionConfig {
    ExtensionConfig::Platform {
        name: "extensionmanager".into(),
        description: String::new(),
        bundled: Some(true),
        available_tools: vec![],
    }
}

fn switch(id: &str, action: &str, name: &str) -> Reply {
    calls(
        id,
        "extensionmanager__manage_extensions",
        json!({"action": action, "extension_name": name}),
    )
}

impl Client {
    async fn load(&mut self, session: &str) {
        self.session = session.to_owned();
        let folder: &Path = &self.folder;
        let params = json!({"sessionId": session, "cwd": folder, "mcpServers": []});
        self.request("session/load", params).await;
    }

    /// The test servers whose tool this chat has.
    async fn has(&self) -> Vec<String> {
        let mut servers: Vec<String> = self
            .agent
            .list_tool_names(&self.session)
            .await
            .iter()
            .filter_map(|tool| tool.strip_suffix("__ping"))
            .map(ToOwned::to_owned)
            .collect();
        servers.sort();
        servers
    }
}

#[test]
fn a_chat_keeps_its_own_extensions_when_it_is_opened_again() {
    run(async {
        let home = Home::new();
        let profile = || vec![manager(), home.extension("one"), home.extension("two")];
        let provider = Scripted::new(vec![switch("off", "disable", "two")]);
        let mut client = home.connect(home.agent(provider, profile()).await);
        client.new_chat(json!([])).await;
        let untouched = client.session.clone();
        client.new_chat(json!([])).await;
        assert_eq!(client.has().await, ["one", "two"]);
        client.turn("Switch two off here").await;
        assert_eq!(client.has().await, ["one"], "{:#?}", client.updates);
        let changed = client.session.clone();
        drop(client);

        // Another day, with an extension installed since.
        let mut extensions = profile();
        extensions.push(home.extension("three"));
        let mut client = home.connect(home.agent(Scripted::new(vec![]), extensions).await);
        client.load(&changed).await;
        assert_eq!(client.has().await, ["one"]);
        client.load(&untouched).await;
        assert_eq!(client.has().await, ["one", "two"]);
        client.new_chat(json!([])).await;
        assert_eq!(client.has().await, ["one", "three", "two"]);
    });
}

#[test]
fn a_limit_takes_away_from_new_and_saved_chats_and_from_the_agent() {
    run(async {
        let home = Home::new();
        let profile = || vec![manager(), home.extension("one"), home.extension("two")];
        let open = |replies, names: Option<&[&str]>| {
            let names = names.map(|names| names.iter().map(ToString::to_string).collect());
            let home = &home;
            async move {
                let agent = home.agent(Scripted::new(replies), profile()).await;
                home.connect(match names {
                    Some(names) => agent.only_extensions(names).unwrap(),
                    None => agent,
                })
            }
        };

        let mut client = open(vec![], None).await;
        client.new_chat(json!([])).await;
        client.turn("Hello").await;
        let both = client.session.clone();

        // Installed and switched on in Biorouter, so nothing but the limit is in the way.
        biorouter::config::set_extension(ExtensionEntry {
            enabled: true,
            config: home.extension("later"),
        });
        let replies = vec![
            switch("on", "enable", "later"),
            Ok(vec![says("It is not on the list.")]),
            switch("off", "disable", "one"),
        ];
        let mut client = open(replies, Some(&["one", "extensionmanager"])).await;
        client.load(&both).await;
        assert_eq!(client.has().await, ["one"], "a saved chat");
        client.turn("Add the other one").await;
        let refused = last(&client.row("on"), "rawOutput").to_string();
        assert!(refused.contains("fixed list of extensions"), "{refused}");
        assert_eq!(
            client.has().await,
            ["one"],
            "after the agent asked for more"
        );
        client.turn("Switch one off here").await;
        assert!(client.has().await.is_empty());
        client.new_chat(json!([])).await;
        assert_eq!(client.has().await, ["one"], "a new chat");

        // The limit belongs to that server. The chat still has the one it held back.
        let mut client = open(vec![], None).await;
        client.load(&both).await;
        assert_eq!(client.has().await, ["two"]);

        let none = open(vec![], Some(&[""])).await;
        assert!(none.agent.list_extensions().await.is_empty());
        let agent = home.agent(Scripted::new(vec![]), profile()).await;
        let Err(error) = agent.only_extensions(vec!["onne".into()]) else {
            panic!("a name that is no extension was taken");
        };
        assert!(error.to_string().contains("no extension named 'onne'"));
    });
}

#[test]
fn an_extension_that_does_not_start_is_said_once_with_the_first_message() {
    run(async {
        let home = Home::new();
        let missing = extension("broken", "/no/such/program", vec![]);
        let provider = Scripted::new(vec![]);
        let profile = vec![manager(), missing, home.extension("one")];
        let mut client = home.connect(home.agent(provider.clone(), profile).await);
        client.new_chat(json!([])).await;
        let chat = client.session.clone();
        assert_eq!(client.words(), "", "nothing before the first message");
        client.turn("Hello").await;
        let words = client.words();
        assert!(words.contains("**broken** did not start"), "{words}");
        assert!(words.contains("could not be started"), "{words}");
        assert!(words.ends_with("All done."), "the turn still runs: {words}");
        assert!(provider
            .system
            .lock()
            .unwrap()
            .contains("not available in this chat: broken"));

        client.turn("Hello again").await;
        client.new_chat(json!([])).await;
        client.turn("Hello from another chat").await;
        assert_eq!(client.words().matches("did not start").count(), 1);
        assert_eq!(client.has().await, ["one"]);

        // It is still the chat's own, so it is there once it works, whatever else changed.
        client.load(&chat).await;
        *provider.replies.lock().unwrap() = vec![switch("off", "disable", "one")].into();
        client.turn("Switch one off here").await;
        let profile = vec![manager(), home.extension("broken"), home.extension("one")];
        let mut client = home.connect(home.agent(Scripted::new(vec![]), profile).await);
        client.load(&chat).await;
        assert_eq!(client.has().await, ["broken"]);
    });
}

#[test]
fn an_idle_chat_closes_its_extensions_and_its_next_message_starts_them() {
    run(async {
        let home = Home::new();
        let provider = Scripted::new(vec![
            calls("before", "one__ping", json!({})),
            Ok(vec![says("First answer.")]),
            calls("after", "editor__ping", json!({})),
        ]);
        let agent = home
            .agent(provider.clone(), vec![home.extension("one")])
            .await
            .close_idle_after(Duration::from_millis(400));
        let mut client = home.connect(agent);
        client.new_chat(json!([home.client_server("editor")])).await;
        client.turn("One").await;
        assert!(last(&client.row("before"), "rawOutput")
            .to_string()
            .contains("pong from one"));

        home.logged("one stopped", 1).await;
        home.logged("editor stopped", 1).await;
        assert!(client.has().await.is_empty());

        client.turn("Two").await;
        home.logged("one started", 2).await;
        assert!(last(&client.row("after"), "rawOutput")
            .to_string()
            .contains("pong from editor"));
        assert!(client.words().ends_with("All done."), "{}", client.words());
        assert!(
            provider.sent().contains("First answer."),
            "the chat goes on where it was"
        );
        home.logged("one stopped", 2).await;
    });
}

#[test]
fn an_idle_chat_whose_tools_do_not_start_says_so_and_can_be_tried_again() {
    run(async {
        let home = Home::new();
        let provider = Scripted::new(vec![]);
        let agent = home
            .agent(provider.clone(), vec![])
            .await
            .close_idle_after(Duration::from_millis(200));
        let mut client = home.connect(agent);
        client.new_chat(json!([home.client_server("editor")])).await;
        home.logged("editor stopped", 1).await;

        let (script, away) = (home.path("server.sh"), home.path("away.sh"));
        std::fs::rename(&script, &away).unwrap();
        let ended = client.turn("Hello").await;
        assert_eq!(ended["stopReason"], "end_turn");
        assert_eq!(
            ended["_meta"][END],
            json!({"outcome": "failed", "code": "tools_not_started", "retryable": true})
        );
        let words = client.words();
        assert!(words.contains("its tools did not start again"), "{words}");
        assert!(provider.requests.lock().unwrap().is_empty());

        std::fs::rename(&away, &script).unwrap();
        client.turn("Hello again").await;
        assert!(client.words().ends_with("All done."), "{}", client.words());
    });
}

#[test]
fn a_chat_that_works_or_waits_is_not_idle() {
    run(async {
        let home = Home::new();
        let provider = Scripted::held(vec![]);
        let agent = home
            .agent(provider.clone(), vec![home.extension("one")])
            .await
            .close_idle_after(Duration::from_millis(100));
        let mut client = home.connect(agent);
        client.new_chat(json!([])).await;
        client.say("long", "One").await;
        provider.asked(1).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(!home.log().contains("stopped"), "{}", home.log());
        provider.answers.add_permits(1);
        client.result("long").await;
        home.logged("one stopped", 1).await;
    });
}

/// A scheduled run is a chat of its own with the profile's extensions, so a server that may not
/// have all of those neither makes nor starts one.
#[test]
fn a_server_with_fewer_extensions_makes_and_runs_no_schedules() {
    run(async {
        let home = Home::new();
        let profile = || vec![home.extension("one"), home.extension("two")];
        let limited = home.agent(Scripted::new(vec![]), profile()).await;
        let limited = limited.only_extensions(vec!["one".into()]).unwrap();
        let mut client = home.connect(limited);
        client.new_chat(json!([])).await;
        for command in [
            "/loop 5m check the job",
            "/schedule @daily check the job",
            "/schedule run daily-meditation",
            "/loop",
        ] {
            client.updates.clear();
            client.turn(command).await;
            let words = client.words();
            assert!(
                words.contains("fixed list of extensions"),
                "{command}: {words}"
            );
        }

        let mut client = home.connect(home.agent(Scripted::new(vec![]), profile()).await);
        client.new_chat(json!([])).await;
        client.turn("/loop").await;
        assert!(
            client.words().contains("No active loops"),
            "{}",
            client.words()
        );
    });
}

#[test]
fn the_agent_knows_it_is_not_in_the_app() {
    run(async {
        let provider = Scripted::new(vec![]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        client.turn("Hello").await;
        let system = provider.system.lock().unwrap().clone();
        assert!(system.contains("not the Biorouter app"), "{system}");
        assert!(system.contains("start in this chat's working folder"));
    });
}
