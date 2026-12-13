biorouter::keep_this_test_binary_off_the_os_credential_store!();

use biorouter::config::BioRouterMode;
use biorouter::model::ModelConfig;
use biorouter::privacy::SessionClassification;
use biorouter::providers::api_client::{ApiClient, AuthMethod};
use biorouter::providers::openai::OpenAiProvider;
use biorouter::session::{SessionManager, SessionType};
use biorouter_acp::server::{serve, serve_ws, BioRouterAcpAgent, BioRouterAcpConfig};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

struct Client {
    replies: Lines<BufReader<ReadHalf<DuplexStream>>>,
    requests: WriteHalf<DuplexStream>,
    server: tokio::task::JoinHandle<anyhow::Result<()>>,
    dir: tempfile::TempDir,
}

impl Client {
    async fn agent(trusted: bool) -> (tempfile::TempDir, Arc<BioRouterAcpAgent>) {
        let dir = tempfile::tempdir().unwrap();
        let agent = Self::configured_agent(&dir, "http://127.0.0.1:1", "unused").await;
        let agent = if trusted {
            agent
        } else {
            agent.deny_stdio_mcp()
        };
        (dir, Arc::new(agent))
    }

    async fn configured_agent(
        dir: &tempfile::TempDir,
        endpoint: &str,
        key: &str,
    ) -> BioRouterAcpAgent {
        let api = ApiClient::new(endpoint.to_owned(), AuthMethod::BearerToken(key.into())).unwrap();
        BioRouterAcpAgent::with_config(BioRouterAcpConfig {
            provider: Arc::new(OpenAiProvider::new(
                api,
                ModelConfig::new("gpt-5-nano").unwrap(),
            )),
            builtins: vec![],
            work_dir: dir.path().into(),
            data_dir: dir.path().into(),
            config_dir: dir.path().into(),
            biorouter_mode: BioRouterMode::Auto,
            extensions: vec![],
        })
        .await
        .unwrap()
    }

    async fn connect(trusted: bool) -> Self {
        let (dir, agent) = Self::agent(trusted).await;
        Self::connect_to(dir, agent)
    }

    fn connect_to(dir: tempfile::TempDir, agent: Arc<BioRouterAcpAgent>) -> Self {
        let (client, server) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(server);
        let server = tokio::spawn(serve(agent, read.compat(), write.compat_write()));
        let (read, requests) = tokio::io::split(client);
        Self {
            replies: BufReader::new(read).lines(),
            requests,
            server,
            dir,
        }
    }

    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), self.replies.next_line())
            .await
            .expect("ACP reply timed out")
            .unwrap()
            .expect("ACP connection closed");
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, id: Value, method: &str, params: Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params, "id": id});
        self.requests
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let reply = self.next().await;
            if reply.get("id").is_some() {
                assert_eq!(reply["id"], id);
                return reply;
            }
            assert_eq!(reply["method"], "session/update");
        }
    }

    async fn close(mut self) {
        self.requests.shutdown().await.unwrap();
        self.wait_for_exit().await;
    }

    async fn wait_for_exit(self) {
        tokio::time::timeout(Duration::from_secs(5), self.server)
            .await
            .expect("server retained the session after EOF")
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn invalid_parameters_are_answered_without_echoing_input_or_closing_the_connection() {
    let mut client = Client::connect(true).await;
    for (id, method, params, field) in [
        (
            json!("bad-init"),
            "initialize",
            json!({"protocolVersion":1, "clientInfo":{"name":"PRIVATE"}}),
            "clientInfo.version",
        ),
        (json!("scalar"), "initialize", json!("PRIVATE"), "params"),
        (
            json!(7),
            "session/new",
            json!({"cwd":"/", "mcpServers":[{"command":"PRIVATE"}]}),
            "mcpServers",
        ),
        (
            json!(8),
            "session/load",
            json!({"cwd":"/","mcpServers":[]}),
            "sessionId",
        ),
        (
            json!(9),
            "session/prompt",
            json!({"sessionId":"PRIVATE","prompt":[{"type":"PRIVATE"}]}),
            "prompt",
        ),
        (
            json!(10),
            "session/set_title",
            json!({"sessionId":"PRIVATE","title":12}),
            "title",
        ),
        (
            json!(11),
            "session/set_config_option",
            json!({"sessionId":"PRIVATE","configId":"model"}),
            "value",
        ),
    ] {
        let reply = client.request(id, method, params).await;
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        assert_eq!(reply["error"]["data"]["field"], field, "{reply}");
        assert!(!reply.to_string().contains("PRIVATE"));
    }
    let reply = client
        .request(json!(12), "initialize", json!({"protocolVersion":1}))
        .await;
    assert_eq!(reply["result"]["protocolVersion"], 1);
    assert_eq!(
        reply["result"]["agentCapabilities"]["sessionCapabilities"]["title"],
        json!({})
    );
    for (id, untrusted) in [
        (13, "token-PRIVATE"),
        (14, "abc123xyz"),
        (15, "no-such-chat"),
    ] {
        let reply = client
            .request(
                json!(id),
                "session/load",
                json!({"sessionId":untrusted, "cwd":client.dir.path(), "mcpServers":[]}),
            )
            .await;
        assert_eq!(reply["error"]["code"], -32602);
        assert!(!reply.to_string().contains(untrusted));
    }
    client.close().await;
}

#[tokio::test]
async fn restricted_transport_does_not_offer_title_or_model_control() {
    let mut client = Client::connect(false).await;
    let reply = client
        .request(json!(1), "initialize", json!({"protocolVersion":1}))
        .await;
    assert_eq!(reply["result"]["protocolVersion"], 1);
    assert!(reply["result"]["agentCapabilities"]["sessionCapabilities"]["title"].is_null());
    for method in ["session/set_title", "session/set_config_option"] {
        let reply = client.request(json!(2), method, json!({})).await;
        assert_eq!(reply["error"]["code"], -32601);
    }
    let reply = client
        .request(
            json!(3),
            "session/new",
            json!({"cwd":client.dir.path(), "mcpServers":[]}),
        )
        .await;
    assert!(reply["result"]["sessionId"].is_string(), "{reply}");
    assert!(reply["result"].get("configOptions").is_none());
    let server = json!({"name":"fixture", "command":"must-never-start", "args":[], "env":[]});
    for method in ["session/new", "session/load"] {
        let mut params = json!({"cwd":client.dir.path(), "mcpServers":[server]});
        if method == "session/load" {
            params["sessionId"] = reply["result"]["sessionId"].clone();
        }
        let denied = client.request(json!(4), method, params).await;
        assert_eq!(denied["error"]["code"], -32602);
        assert!(denied["error"]["data"]
            .as_str()
            .unwrap()
            .contains("stdio MCP"));
    }
    client.close().await;
}

#[tokio::test]
async fn title_and_model_setters_return_the_stored_values() {
    let mut client = Client::connect(true).await;
    let init = client
        .request(
            json!("init"),
            "initialize",
            json!({"protocolVersion":1, "clientInfo":{"name":"Editor", "version":"1"}}),
        )
        .await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    let opened = client
        .request(
            json!("new"),
            "session/new",
            json!({"cwd":client.dir.path(),"mcpServers":[]}),
        )
        .await;
    let id = &opened["result"]["sessionId"];
    assert!(id.is_string(), "{opened}");
    let model = &opened["result"]["configOptions"][0];
    assert_eq!(model["category"], "model");
    assert_eq!(model["currentValue"], "gpt-5-nano");
    let renamed = client
        .request(
            json!(1),
            "session/set_title",
            json!({"sessionId":id,"title":"  Receptor  families "}),
        )
        .await;
    assert_eq!(renamed["result"]["title"], "Receptor families");
    let update = client.next().await;
    assert_eq!(update["method"], "session/update");
    assert_eq!(update["params"]["sessionId"], *id);
    assert_eq!(
        update["params"]["update"],
        json!({"sessionUpdate":"session_info_update","title":"Receptor families"})
    );
    let invalid = client
        .request(
            json!(2),
            "session/set_config_option",
            json!({"sessionId":id,"configId":"model","value":"missing-model"}),
        )
        .await;
    assert_eq!(invalid["error"]["code"], -32602);
    let selected = client
        .request(
            json!(3),
            "session/set_config_option",
            json!({"sessionId":id,"configId":"model","value":model["currentValue"]}),
        )
        .await;
    assert_eq!(
        selected["result"]["configOptions"],
        opened["result"]["configOptions"]
    );
    client.close().await;
}

#[tokio::test]
async fn stdin_eof_drains_pipelined_replies_including_a_spawned_request() {
    let mut client = Client::connect(true).await;
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
        json!({"jsonrpc":"2.0","method":"_client_status","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"session/set_config_option","params":{"sessionId":"unknown","configId":"model","value":"missing"}}),
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"unknown"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{"clientInfo":{"name":"private"},"protocolVersion":1}}),
    ].map(|request|request.to_string()).join("\n");
    client.requests.write_all(input.as_bytes()).await.unwrap();
    client.requests.shutdown().await.unwrap();
    let mut replies = [
        client.next().await,
        client.next().await,
        client.next().await,
    ];
    replies.sort_by_key(|reply| reply["id"].as_u64().unwrap());
    assert_eq!(replies[0]["result"]["protocolVersion"], 1);
    assert_eq!(replies[1]["id"], 2);
    assert!(replies[1]["error"].is_object());
    assert_eq!(replies[2]["error"]["code"], -32602);
    client.wait_for_exit().await;
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn websocket(
    agent: Arc<BioRouterAcpAgent>,
) -> (Socket, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        serve_ws(agent, ws).await
    });
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
        .await
        .unwrap();
    (socket, server)
}

async fn ws_request(socket: &mut Socket, id: usize, method: &str, params: Value) -> Value {
    let request = json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params});
    socket
        .send(Message::text(request.to_string()))
        .await
        .unwrap();
    let message = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .expect("WebSocket reply timed out")
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(
        reply["id"], id,
        "unexpected session update or reply: {reply}"
    );
    reply
}

#[tokio::test]
async fn websocket_cannot_claim_an_unbound_history() {
    let (dir, agent) = Client::agent(true).await;
    let manager = SessionManager::new(dir.path().into());
    let chat = manager
        .create_session(dir.path().into(), "Imported".into(), SessionType::User)
        .await
        .unwrap();
    manager
        .add_message(
            &chat.id,
            &biorouter::conversation::message::Message::user().with_text("saved history"),
        )
        .await
        .unwrap();
    let (mut socket, _server) = websocket(agent).await;
    let init = ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    let reply = ws_request(
        &mut socket,
        2,
        "session/load",
        json!({"sessionId":chat.id, "cwd":dir.path(), "mcpServers":[]}),
    )
    .await;
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(!reply.to_string().contains("saved history"));
    let saved = manager.get_session(&chat.id, true).await.unwrap();
    assert!(saved.provider_name.is_none() && saved.model_config.is_none());
    assert_eq!(saved.message_count, 1);
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn websocket_load_preserves_the_saved_provider() {
    let (dir, agent) = Client::agent(true).await;
    let manager = SessionManager::new(dir.path().into());
    let create = || manager.create_session(dir.path().into(), "Chat".into(), SessionType::User);
    let (mut socket, _server) = websocket(agent).await;
    let init = ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    let load = |id: &str| json!({"sessionId":id, "cwd":dir.path(), "mcpServers":[]});
    let default = ModelConfig::new("gpt-5-nano").unwrap();
    let mut different_settings = default.clone();
    different_settings.request_params = Some([("account".into(), json!("other-account"))].into());
    for (name, model) in [
        ("openai", Some(ModelConfig::new("gpt-4.1").unwrap())),
        ("other-provider", Some(default.clone())),
        ("openai", Some(different_settings)),
        ("openai", None),
    ] {
        let chat = create().await.unwrap();
        if model.is_some() {
            let first = ws_request(&mut socket, 6, "session/load", load(&chat.id)).await;
            assert!(first["result"].is_object(), "{first}");
        }
        let mut update = manager.update(&chat.id).provider_name(name);
        if let Some(config) = model.clone() {
            update = update.model_config(config);
        }
        update.apply().await.unwrap();
        manager
            .add_message(
                &chat.id,
                &biorouter::conversation::message::Message::user().with_text("history"),
            )
            .await
            .unwrap();
        let denied = ws_request(&mut socket, 2, "session/load", load(&chat.id)).await;
        let saved = manager.get_session(&chat.id, false).await.unwrap();
        assert_eq!(saved.provider_name.as_deref(), Some(name));
        assert_eq!(json!(saved.model_config), json!(model));
        assert_eq!(denied["error"]["code"], -32602, "{denied}");
        assert!(!denied.to_string().contains("other-account"));
        assert!(!denied.to_string().contains(name));
    }

    let chat = create().await.unwrap();
    for id in [3, 4] {
        let opened = ws_request(&mut socket, id, "session/load", load(&chat.id)).await;
        assert!(opened["result"].is_object(), "{opened}");
        assert!(opened["result"].get("configOptions").is_none());
        let saved = manager.get_session(&chat.id, false).await.unwrap();
        assert_eq!(saved.provider_name.as_deref(), Some("openai"));
        assert_eq!(json!(saved.model_config), json!(default));
    }
    manager
        .update(&chat.id)
        .raise_privacy(SessionClassification::Private, "test")
        .apply()
        .await
        .unwrap();
    let private = ws_request(&mut socket, 5, "session/load", load(&chat.id)).await;
    assert!(private["error"].is_object(), "{private}");
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn websocket_registry_resumes_require_the_original_server() {
    let (dir, agent) = Client::agent(true).await;
    let (mut first, _server) = websocket(agent.clone()).await;
    ws_request(&mut first, 1, "initialize", json!({"protocolVersion":1})).await;
    let chat = ws_request(
        &mut first,
        2,
        "session/new",
        json!({"cwd":dir.path(),"mcpServers":[]}),
    )
    .await;
    let id = chat["result"]["sessionId"].as_str().unwrap();
    first.close(None).await.unwrap();

    let params = json!({"sessionId":id, "cwd":dir.path(), "mcpServers":[]});
    for (endpoint, key) in [
        ("http://127.0.0.1:2", "unused"),
        ("http://127.0.0.1:1", "changed-key"),
        ("http://127.0.0.1:1", "unused"),
    ] {
        let other = Client::configured_agent(&dir, endpoint, key).await;
        let (mut socket, _server) = websocket(Arc::new(other)).await;
        ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
        let denied = ws_request(&mut socket, 2, "session/load", params.clone()).await;
        assert_eq!(denied["error"]["code"], -32602, "{denied}");
        assert!(!denied.to_string().contains(key));
        assert!(!denied.to_string().contains(endpoint));
        socket.close(None).await.unwrap();
    }
    let (mut socket, _server) = websocket(agent).await;
    ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
    let resumed = ws_request(&mut socket, 2, "session/load", params).await;
    assert!(resumed["result"].is_object(), "{resumed}");
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn websocket_loses_access_after_stdio_rebinds_the_same_model_to_another_key() {
    let (dir, agent) = Client::agent(true).await;
    let (mut socket, _server) = websocket(agent).await;
    ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
    let chat = ws_request(
        &mut socket,
        2,
        "session/new",
        json!({"cwd":dir.path(),"mcpServers":[]}),
    )
    .await;
    let id = chat["result"]["sessionId"].as_str().unwrap();
    let params = json!({"sessionId":id, "cwd":dir.path(), "mcpServers":[]});
    let replacement = Client::configured_agent(&dir, "http://127.0.0.1:1", "replacement-key").await;
    let mut stdio = Client::connect_to(dir, Arc::new(replacement));
    stdio
        .request(json!(1), "initialize", json!({"protocolVersion":1}))
        .await;
    let rebound = stdio
        .request(json!(2), "session/load", params.clone())
        .await;
    assert_eq!(
        rebound["result"]["configOptions"][0]["currentValue"],
        "gpt-5-nano"
    );

    let denied = ws_request(&mut socket, 3, "session/load", params).await;
    assert_eq!(denied["error"]["code"], -32602, "{denied}");
    let denied = ws_request(
        &mut socket,
        4,
        "session/prompt",
        json!({
            "sessionId":id, "prompt":[{"type":"text", "text":"hello"}]
        }),
    )
    .await;
    assert!(denied["error"].is_object(), "{denied}");
    socket.close(None).await.unwrap();
    stdio.close().await;
}

#[tokio::test]
async fn websocket_refuses_a_turn_after_a_saved_binding_changes() {
    let (dir, agent) = Client::agent(true).await;
    let manager = SessionManager::new(dir.path().into());
    let (mut socket, _server) = websocket(agent).await;
    ws_request(&mut socket, 1, "initialize", json!({"protocolVersion":1})).await;
    let chat = ws_request(
        &mut socket,
        2,
        "session/new",
        json!({"cwd":dir.path(),"mcpServers":[]}),
    )
    .await;
    let id = chat["result"]["sessionId"].as_str().unwrap();
    let mut changed = ModelConfig::new("gpt-5-nano").unwrap();
    changed.request_params = Some([("account".into(), json!("other-account"))].into());
    manager
        .update(id)
        .model_config(changed.clone())
        .apply()
        .await
        .unwrap();

    let denied = ws_request(
        &mut socket,
        3,
        "session/prompt",
        json!({
            "sessionId":id, "prompt":[{"type":"text", "text":"hello"}]
        }),
    )
    .await;
    assert!(denied["error"]["data"]
        .as_str()
        .unwrap()
        .contains("provider configuration changed"));
    assert!(!denied.to_string().contains("other-account"));
    let saved = manager.get_session(id, false).await.unwrap();
    assert_eq!(json!(saved.model_config), json!(changed));
    assert_eq!(saved.message_count, 0);
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn websocket_close_releases_the_handler() {
    let (_dir, agent) = Client::agent(false).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut socket, server) = websocket(agent).await;
        socket.close(None).await.unwrap();
        assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
        server.await.unwrap().unwrap();
    })
    .await
    .expect("WebSocket close did not release the handler");
}

#[tokio::test]
async fn malformed_json_does_not_echo_the_line_or_prevent_shutdown() {
    let mut client = Client::connect(true).await;
    client.requests.write_all(b"{PRIVATE\n").await.unwrap();
    client.requests.shutdown().await.unwrap();
    let error = client.next().await;
    assert_eq!(error["error"]["code"], -32700);
    assert!(!error.to_string().contains("PRIVATE"));
    client.wait_for_exit().await;
}
