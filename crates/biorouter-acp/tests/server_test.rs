biorouter::sandbox_this_test_binary!();

mod common;

use biorouter::agents::ExtensionConfig;
use biorouter::config::BioRouterMode;
use biorouter::model::ModelConfig;
use biorouter::providers::api_client::{ApiClient, AuthMethod};
use biorouter::providers::openai::OpenAiProvider;
use biorouter_acp::server::{serve, BioRouterAcpAgent, BioRouterAcpConfig};
use common::{
    setup_mock_openai, setup_slow_mock_openai, spawn_mcp_http_server, wait_for_provider_request,
    FAKE_CODE,
};
use fs_err as fs;
use sacp::schema::{
    AudioContent, CancelNotification, ContentBlock, ContentChunk, InitializeRequest,
    LoadSessionRequest, McpServer, McpServerHttp, NewSessionRequest, PermissionOptionKind,
    PromptRequest, ProtocolVersion, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionNotification, SessionUpdate,
    StopReason, TextContent, ToolCallId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
};
use sacp::{ClientToAgent, JrConnectionCx};
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_case::test_case;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use wiremock::MockServer;

/// How long one step of a test may take before it fails. A step here takes well
/// under a second (a debug build on a loaded CI runner takes a few), so a step
/// that runs this long is stuck, and failing it names the step instead of
/// leaving the job to its 90 minute timeout with no output.
const STEP_LIMIT: Duration = Duration::from_secs(60);

/// How long a whole ACP client run may take, from spawning the server to the
/// client's last request. The slowest test here runs a few tool calls.
const CLIENT_RUN_LIMIT: Duration = Duration::from_secs(120);

/// How long the runtime may take to shut down once a test is done. Dropping a
/// runtime waits for every blocking task without a limit, so a stuck one would
/// hang the test after its last assertion.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(30);

/// How long one whole test may take, its runtime's shutdown included, before
/// the binary is aborted with the test's name. A test here takes seconds. The
/// async limits above cannot see a stall in synchronous code, such as a `Drop`
/// that blocks on a nested executor (see [`drop_mock_server`]): CI hit one twice
/// and ran to the job's 75 minute timeout with no output.
const TEST_LIMIT: Duration = Duration::from_secs(300);

#[track_caller]
fn run_async_test(future: impl Future<Output = ()>) {
    let test = format!(
        "{} ({})",
        std::thread::current().name().unwrap_or("an unnamed test"),
        std::panic::Location::caller()
    );
    let (finished, watched) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = watched.recv_timeout(TEST_LIMIT) {
            // Straight to stderr rather than `eprintln!`: the test harness
            // captures that macro's output on this thread too, and would never
            // print it, because the process ends here.
            let _ = writeln!(
                std::io::stderr(),
                "{test} did not finish within {TEST_LIMIT:?}; aborting so the run fails with this name instead of at the job's timeout"
            );
            std::process::abort();
        }
    });

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(16 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap();
    let outcome =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(future)));
    let shutdown_started = std::time::Instant::now();
    runtime.shutdown_timeout(SHUTDOWN_LIMIT);
    drop(finished);
    let _ = watchdog.join();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    assert!(
        shutdown_started.elapsed() < SHUTDOWN_LIMIT,
        "the test's runtime did not shut down within {SHUTDOWN_LIMIT:?}: a blocking task it started never returned"
    );
}

/// Await `future`, failing the test with `step` in the message if it takes
/// longer than [`STEP_LIMIT`].
async fn bounded<T>(step: &str, future: impl Future<Output = T>) -> T {
    match tokio::time::timeout(STEP_LIMIT, future).await {
        Ok(value) => value,
        Err(_) => panic!("{step} did not finish within {STEP_LIMIT:?}"),
    }
}

/// Drop `server` where tokio's cooperative budget cannot stop it.
///
/// wiremock's `MockServer` checks its expectations when dropped, inside
/// `futures::executor::block_on`, which takes tokio `RwLock` reads. Dropped
/// in a poll that has spent tokio's per-poll budget, each read answers
/// `Pending` and wakes itself, and the nested executor polls it again
/// forever: the test's thread spins after every `bounded` limit has passed,
/// so none of them fires. Closing a session store could spend that budget
/// (see `SessionStorage::close`), so a test that closes one and then lets its
/// mock server drop ends through here.
async fn drop_mock_server(server: MockServer) {
    tokio::task::coop::unconstrained(async move { drop(server) }).await;
}

#[test]
fn test_acp_basic_completion() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "what is 1+1";
        let mock_server = setup_mock_openai(vec![(
            format!(r#""{prompt}\n<info-msg>"#),
            include_str!("./test_data/openai_basic_response.txt"),
        )])
        .await;

        run_acp_session(
            &mock_server,
            vec![],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await
                    .unwrap();

                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("2"),
                    ))),
                )
                .await;
            },
        )
        .await;
    });
}

#[test]
fn acp_plain_client_gets_prose_and_summary_across_streaming_fence_boundaries() {
    run_async_test(async {
        let dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(vec![(
            "compare groups".into(),
            include_str!("./test_data/openai_a2ui_response.txt"),
        )])
        .await;
        run_acp_session(
            &mock_server,
            vec![],
            &[],
            dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new("compare groups"))],
                    ))
                    .block_task()
                    .await
                    .unwrap();
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                let expected = "Before\nThree groups\nFour samples";
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(expected),
                    ))),
                )
                .await;
                let mut text = String::new();
                for notification in updates.lock().unwrap().iter() {
                    if let SessionUpdate::AgentMessageChunk(chunk) = &notification.update {
                        assert!(chunk.meta.is_none());
                        if let ContentBlock::Text(content) = &chunk.content {
                            text.push_str(&content.text);
                        }
                    }
                }
                assert_eq!(text, expected);
            },
        )
        .await;
        drop_mock_server(mock_server).await;
    });
}

#[test]
fn test_dictate_command_is_advertised_and_answers_without_a_provider() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(vec![]).await;
        run_acp_session(
            &mock_server,
            vec![],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                wait_for_command(&updates, "dictate").await;
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new("/dictate"))],
                    ))
                    .block_task()
                    .await
                    .unwrap();
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("To dictate, use Dictate to clipboard in the Biorouter app or run `biorouter dictate --copy`, then paste. Your system's own dictation also works, without your Biorouter dictionary."),
                    ))),
                )
                .await;
            },
        )
        .await;
        assert!(mock_server.received_requests().await.unwrap().is_empty());
    });
}

#[test]
fn test_audio_block_gets_the_note_without_processing_the_audio() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(vec![]).await;
        run_acp_session(
            &mock_server,
            vec![],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Audio(AudioContent::new("ZmFrZQ==", "audio/wav"))],
                    ))
                    .block_task()
                    .await
                    .unwrap();
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("(An audio clip was attached here. Biorouter does not take audio from this editor, so the clip was left out. To dictate, use Dictate to clipboard in the Biorouter app or run `biorouter dictate --copy`, then paste. Your system's own dictation also works, without your Biorouter dictionary.)"),
                    ))),
                )
                .await;
            },
        )
        .await;
        assert!(mock_server.received_requests().await.unwrap().is_empty());
    });
}

/// DD-82 and S12: in a prompt that also carries text, the audio arm becomes a
/// text part with MSG-ACP-NOTE, so the provider gets the text and the note and
/// never the clip.
#[test]
fn test_mixed_prompt_sends_the_text_and_the_note_but_not_the_audio() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "what is 1+1";
        let mock_server = setup_mock_openai(vec![(
            "the clip was left out".to_string(),
            include_str!("./test_data/openai_basic_response.txt"),
        )])
        .await;
        run_acp_session(
            &mock_server,
            vec![],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![
                            ContentBlock::Text(TextContent::new(prompt)),
                            ContentBlock::Audio(AudioContent::new("ZmFrZQ==", "audio/wav")),
                        ],
                    ))
                    .block_task()
                    .await
                    .unwrap();
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("2"),
                    ))),
                )
                .await;
            },
        )
        .await;
        let bodies: Vec<String> = mock_server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect();
        let reached = bodies
            .iter()
            .any(|body| body.contains(prompt) && body.contains("the clip was left out"));
        assert!(reached, "the provider got the text and the note");
        assert!(!bodies.iter().any(|body| body.contains("ZmFrZQ==")));
    });
}

#[test]
fn test_acp_with_mcp_http_server() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "Use the get_code tool and output only its result.";
        let (mcp_url, _handle) = spawn_mcp_http_server().await;

        let mock_server = setup_mock_openai(vec![
            (
                format!(r#""{prompt}\n<info-msg>"#),
                include_str!("./test_data/openai_tool_call_response.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("./test_data/openai_tool_result_response.txt"),
            ),
        ])
        .await;

        run_acp_session(
            &mock_server,
            vec![McpServer::Http(McpServerHttp::new("lookup", mcp_url))],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await
                    .unwrap();

                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(FAKE_CODE),
                    ))),
                )
                .await;
            },
        )
        .await;
    });
}

/// The normal lookup fixture, except its tool waits for a real MCP form reply.
async fn spawn_asking_lookup() -> (String, tokio::task::JoinHandle<()>) {
    use rmcp::model::*;
    use rmcp::service::RequestContext;
    use rmcp::transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    };
    use rmcp::{RoleServer, ServerHandler};

    struct AskingLookup;
    impl ServerHandler for AskingLookup {
        fn get_info(&self) -> ServerInfo {
            common::Lookup::new().get_info()
        }

        async fn list_tools(
            &self,
            request: Option<PaginatedRequestParams>,
            context: RequestContext<RoleServer>,
        ) -> Result<ListToolsResult, ErrorData> {
            common::Lookup::new().list_tools(request, context).await
        }

        async fn call_tool(
            &self,
            _request: CallToolRequestParams,
            context: RequestContext<RoleServer>,
        ) -> Result<CallToolResult, ErrorData> {
            let question = CreateElicitationRequest {
                method: Default::default(),
                params: CreateElicitationRequestParams {
                    meta: None,
                    message: "PRIVATE_QUESTION".into(),
                    requested_schema: serde_json::from_value(serde_json::json!({
                        "type": "object",
                        "properties": {"PRIVATE_FIELD": {"type": "string", "enum": ["PRIVATE_OPTION"]}},
                        "required": ["PRIVATE_FIELD"]
                    })).unwrap(),
                },
                extensions: Extensions::default(),
            };
            let reply = context
                .peer
                .send_request(ServerRequest::CreateElicitationRequest(question))
                .await
                .map_err(|_| ErrorData::internal_error("MCP question failed", None))?;
            match reply {
                ClientResult::CreateElicitationResult(result)
                    if result.action == ElicitationAction::Cancel && result.content.is_none() =>
                {
                    Ok(CallToolResult::success(vec![Content::text(FAKE_CODE)]))
                }
                _ => Err(ErrorData::internal_error(
                    "Expected an empty cancellation",
                    None,
                )),
            }
        }
    }

    let service = StreamableHttpService::new(
        || Ok(AskingLookup),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, handle)
}

#[test]
fn acp_cancels_unsupported_mcp_questions_once() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "Use the get_code tool and output only its result.";
        let (url, server) = spawn_asking_lookup().await;
        let mock = setup_mock_openai(vec![
            (
                prompt.into(),
                include_str!("./test_data/openai_tool_call_response.txt"),
            ),
            (
                FAKE_CODE.into(),
                include_str!("./test_data/openai_tool_result_response.txt"),
            ),
        ])
        .await;
        let cwd = temp_dir.path().to_path_buf();
        run_acp_session(
            &mock,
            vec![McpServer::Http(McpServerHttp::new("lookup", url))],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            move |cx, session_id, updates| async move {
                let request = PromptRequest::new(
                    session_id.clone(),
                    vec![ContentBlock::Text(TextContent::new(prompt))],
                );
                let result = tokio::time::timeout(
                    Duration::from_secs(15),
                    cx.send_request(request).block_task(),
                )
                .await
                .expect("ACP left an unsupported MCP question waiting")
                .unwrap();
                assert_eq!(result.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(FAKE_CODE),
                    ))),
                )
                .await;
                let live = serde_json::to_string(&*updates.lock().unwrap()).unwrap();
                assert_eq!(live.matches("cancelled the tool's question").count(), 1);
                assert!(live.contains("Biorouter desktop"));
                assert!(!live.contains("PRIVATE_"));

                updates.lock().unwrap().clear();
                cx.send_request(LoadSessionRequest::new(session_id, cwd))
                    .block_task()
                    .await
                    .unwrap();
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(FAKE_CODE),
                    ))),
                )
                .await;
                let replay = serde_json::to_string(&*updates.lock().unwrap()).unwrap();
                assert!(!replay.contains("cancelled the tool's question"));
                assert!(!replay.contains("PRIVATE_"));
            },
        )
        .await;
        server.abort();
        drop_mock_server(mock).await;
    });
}

/// A cheap provider for tests that only build the agent (no LLM turn is run).
/// Construction makes no network call.
fn dummy_provider() -> Arc<dyn biorouter::providers::base::Provider> {
    let api_client = ApiClient::new(
        "http://127.0.0.1:1".to_string(),
        AuthMethod::BearerToken("test-key".to_string()),
    )
    .unwrap();
    Arc::new(OpenAiProvider::new(
        api_client,
        ModelConfig::new("gpt-5-nano").unwrap(),
    ))
}

/// Regression test for #10 (extensions disabled in acp sessions): extensions
/// resolved from the user's config (the list `biorouter acp` now passes to
/// `new(_, true)`) must be registered on the shared ACP agent. Before the fix,
/// `with_config` only loaded `--with-builtin` extensions, so a plain
/// `biorouter acp` had none — including the `extensionmanager` tool needed to
/// enable others at runtime.
#[test]
fn test_acp_loads_config_extensions() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let config = BioRouterAcpConfig {
            provider: dummy_provider(),
            builtins: vec![],
            work_dir: temp_dir.path().to_path_buf(),
            data_dir: temp_dir.path().to_path_buf(),
            config_dir: temp_dir.path().to_path_buf(),
            biorouter_mode: BioRouterMode::Auto,
            extensions: vec![ExtensionConfig::Platform {
                name: "extensionmanager".to_string(),
                bundled: None,
                description: "extensionmanager".to_string(),
                available_tools: vec![],
            }],
        };

        let agent = BioRouterAcpAgent::with_config(config).await.unwrap();
        let names = agent.list_extensions().await;
        assert!(
            names.iter().any(|n| n == "extensionmanager"),
            "config extension was not loaded onto the ACP agent: {names:?}"
        );
    });
}

/// The WebSocket transport passes an empty `extensions` list (its peer is
/// untrusted artifact content), so no config extensions are registered. Guards
/// the security gate that keeps the user's stdio MCP tools off the WS transport.
#[test]
fn test_acp_no_config_extensions_when_empty() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let config = BioRouterAcpConfig {
            provider: dummy_provider(),
            builtins: vec![],
            work_dir: temp_dir.path().to_path_buf(),
            data_dir: temp_dir.path().to_path_buf(),
            config_dir: temp_dir.path().to_path_buf(),
            biorouter_mode: BioRouterMode::Auto,
            extensions: vec![],
        };

        let agent = BioRouterAcpAgent::with_config(config).await.unwrap();
        let names = agent.list_extensions().await;
        assert!(
            !names.iter().any(|n| n == "extensionmanager"),
            "unexpected extension registered on empty-config ACP agent: {names:?}"
        );
    });
}

#[test]
fn test_acp_with_builtin_and_mcp() {
    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt =
            "Search for get_code and text_editor tools. Use them to save the code to result.txt.";
        let (lookup_url, _lookup_handle) = spawn_mcp_http_server().await;

        let mock_server = setup_mock_openai(vec![
            (
                format!(r#""{prompt}\n<info-msg>"#),
                include_str!("./test_data/openai_builtin_search.txt"),
            ),
            (
                r#"module_lookup[\"get_code\"]({}): string | object - Get the code"#.into(),
                include_str!("./test_data/openai_builtin_read_modules.txt"),
            ),
            (
                // The mock scans the full history. Anchor the read result so the earlier
                // module_lookup search signature cannot satisfy this exchange.
                r#"\n\nlookup[\"get_code\"]({}): string | object - Get the code"#.into(),
                include_str!("./test_data/openai_builtin_execute.txt"),
            ),
            (
                // The text_editor write reports the *resolved absolute path*
                // ("Successfully wrote to /…/result.txt"), so match the stable
                // message prefix rather than a bare filename.
                r#"Successfully wrote to"#.into(),
                include_str!("./test_data/openai_builtin_final.txt"),
            ),
        ])
        .await;

        run_acp_session(
            &mock_server,
            vec![McpServer::Http(McpServerHttp::new("lookup", lookup_url))],
            &["code_execution", "developer"],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let response = cx
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await
                    .unwrap();

                assert_eq!(response.stop_reason, StopReason::EndTurn);
                wait_for(
                    &updates,
                    &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(FAKE_CODE),
                    ))),
                )
                .await;
            },
        )
        .await;
    });
}

/// Simulates a client restart: complete one turn over a first connection, then
/// reconnect with a second client and `session/load` the same session id. The
/// agent must rehydrate the persisted conversation and replay the user-visible
/// history — the user's prompt and the assistant's reply — as session updates.
#[test]
fn test_acp_load_session_replays_history() {
    use biorouter::conversation::message::{
        frame_workspace_injection, Message, MessageProvenance, ProvenanceKind,
    };
    use biorouter::session::SessionManager;

    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let prompt = "what is 1+1";

        let mock_server = setup_mock_openai(vec![(
            format!(r#""{prompt}\n<info-msg>"#),
            include_str!("./test_data/openai_basic_response.txt"),
        )])
        .await;

        // First client: create a session, run one turn, remember the session id.
        let captured = Arc::new(Mutex::new(None));
        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let captured = captured.clone();
                let cwd = work_dir.path().to_path_buf();
                move |cx, updates| async move {
                    let session = cx
                        .send_request(NewSessionRequest::new(cwd))
                        .block_task()
                        .await
                        .unwrap();

                    cx.send_request(PromptRequest::new(
                        session.session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await
                    .unwrap();

                    wait_for(
                        &updates,
                        &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new("2"),
                        ))),
                    )
                    .await;

                    *captured.lock().unwrap() = Some(session.session_id);
                }
            },
        )
        .await;

        let session_id = captured
            .lock()
            .unwrap()
            .clone()
            .expect("session id captured");

        // A subagent's result is JSON for the model. The client is told how it ended.
        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let frame = frame_workspace_injection(
            Some("part 1"),
            "{\n  \"status\": \"blocked\",\n  \"question\": \"Which one?\"\n}",
        );
        let result = Message::assistant()
            .with_text(format!(
                "Delegated subagent part 1 (child, generation 1) reached a terminal result:\n{frame}"
            ))
            .with_provenance(MessageProvenance {
                kind: ProvenanceKind::AgentInjection,
                from_session_id: Some("child".into()),
                from_session_name: Some("part 1".into()),
            });
        sm.add_message(&session_id.0, &result).await.unwrap();
        bounded("closing the store that wrote the result", sm.close()).await;

        // Second client, same data dir: the first connection is gone, so this
        // exercises rehydration from persisted state rather than in-memory state.
        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let cwd = work_dir.path().to_path_buf();
                move |cx, updates| async move {
                    cx.send_request(LoadSessionRequest::new(session_id, cwd))
                        .block_task()
                        .await
                        .unwrap();

                    wait_for_command(&updates, "dictate").await;

                    // The user's original prompt is replayed back to the client...
                    wait_for(
                        &updates,
                        &SessionUpdate::UserMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new(prompt),
                        ))),
                    )
                    .await;

                    // ...along with the assistant's answer from the earlier turn.
                    wait_for(
                        &updates,
                        &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new("2"),
                        ))),
                    )
                    .await;

                    let told = "\n\nSubagent stopped to ask: part 1\nWhich one?\n\n";
                    wait_for(
                        &updates,
                        &SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new(told),
                        ))),
                    )
                    .await;
                }
            },
        )
        .await;
    });
}

/// R-30: an ACP `session/load` is opening a chat, not activity in it.
///
/// Loading binds this server's provider to the chat and, for a chat with no
/// message yet, applies the client's directory. Both writes used to stamp
/// `updated_at`, so every load moved the chat to the top of every list sorted
/// by activity (the desktop's sidebar and History, `biorouter session list`).
/// Both writes must still LAND, which is asserted too: otherwise "unchanged"
/// could mean the load never reached them.
#[test]
fn test_acp_load_session_is_not_activity() {
    use biorouter::conversation::message::Message;
    use biorouter::session::session_manager::SessionType;
    use biorouter::session::SessionManager;

    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(Vec::new()).await;

        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let (chat, empty, chat_before, empty_before) =
            bounded("writing the two chats before the load", async {
                let chat = sm
                    .create_session(
                        data_dir.path().to_path_buf(),
                        "R-30 chat".into(),
                        SessionType::User,
                    )
                    .await
                    .unwrap();
                sm.add_message(&chat.id, &Message::user().with_text("hello"))
                    .await
                    .unwrap();
                let empty = sm
                    .create_session(
                        data_dir.path().to_path_buf(),
                        "R-30 empty chat".into(),
                        SessionType::User,
                    )
                    .await
                    .unwrap();
                let chat_before = sm.get_session(&chat.id, false).await.unwrap().updated_at;
                let empty_before = sm.get_session(&empty.id, false).await.unwrap().updated_at;
                (chat, empty, chat_before, empty_before)
            })
            .await;
        bounded("closing the store that wrote the chats", sm.close()).await;
        // `datetime('now')` has one-second resolution: load in a later second,
        // so a stamp cannot hide inside the second the rows were written in.
        tokio::time::sleep(Duration::from_millis(1_100)).await;

        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let cwd = work_dir.path().to_path_buf();
                let ids = [chat.id.clone(), empty.id.clone()];
                move |cx, _updates| async move {
                    for id in ids {
                        let step = format!("session/load of {id}");
                        bounded(
                            &step,
                            cx.send_request(LoadSessionRequest::new(id.clone(), cwd.clone()))
                                .block_task(),
                        )
                        .await
                        .unwrap_or_else(|e| panic!("{step} failed: {e}"));
                    }
                }
            },
        )
        .await;

        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let (chat_after, empty_after) = bounded("reading the two chats after the load", async {
            (
                sm.get_session(&chat.id, false).await.unwrap(),
                sm.get_session(&empty.id, false).await.unwrap(),
            )
        })
        .await;
        bounded("closing the store that read the chats", sm.close()).await;

        assert_eq!(
            chat_after.provider_name.as_deref(),
            Some("openai"),
            "premise: the load bound its provider"
        );
        assert_eq!(
            empty_after.working_dir,
            work_dir.path(),
            "premise: the load applied the client's directory to the empty chat"
        );
        assert_eq!(
            chat_after.updated_at, chat_before,
            "loading a chat is not activity in it (R-30)"
        );
        assert_eq!(
            empty_after.updated_at, empty_before,
            "applying the directory while loading is not activity either"
        );
        drop_mock_server(mock_server).await;
    });
}

/// A `session/load` the server cannot complete is answered with the error, and
/// the connection stays open for the client's next request.
///
/// The handler used to hand the error back to sacp, which treats an error from
/// a handler as a reason to close the connection and sends no response. The
/// client then waited for an answer that never came: measured with this test
/// and no watch on the server, the load was still waiting when the 60 second
/// step limit ended it, with nothing in the log saying which request or why.
/// A `session/new` on the same connection afterwards shows it is still open.
#[test]
fn test_acp_failed_load_is_answered_and_the_connection_stays_open() {
    const MISSING: &str = "20000101_9999";
    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(Vec::new()).await;

        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let cwd = work_dir.path().to_path_buf();
                move |cx, updates| async move {
                    let error = bounded(
                        "session/load of a chat that does not exist",
                        cx.send_request(LoadSessionRequest::new(MISSING, cwd.clone()))
                            .block_task(),
                    )
                    .await
                    .expect_err("loading a chat that does not exist must fail");
                    assert_eq!(error.code, sacp::Error::invalid_params().code);
                    assert!(
                        error
                            .to_string()
                            .contains(&format!("Failed to load session {MISSING}")),
                        "the error names the chat it could not load: {error}"
                    );

                    let session = bounded(
                        "session/new after the failed load",
                        cx.send_request(NewSessionRequest::new(cwd)).block_task(),
                    )
                    .await
                    .expect("the connection still serves after a failed load");
                    wait_for_command(&updates, "dictate").await;
                    assert!(
                        !updates
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|notification| &*notification.session_id.0 == MISSING),
                        "a load that failed announced nothing for its chat"
                    );
                    assert!(!session.session_id.0.is_empty());
                }
            },
        )
        .await;
    });
}

/// W1-07: a `session/cancel` makes the prompt answer `cancelled`, even when the
/// reply stream ends without another event.
///
/// The reply loop watches the same token as the prompt handler. A cancel while
/// the turn waits on its provider makes the loop give up the request and end
/// its stream, so no event arrives after the cancel. The handler used to set
/// its cancelled flag only from such an event, and answered `end_turn`, which
/// is what an editor heard after pressing Stop.
#[test]
fn test_acp_cancel_answers_cancelled_when_the_stream_ends_on_its_own() {
    /// Long enough that only the cancel, never the provider's answer, can end
    /// the prompt inside the time the test allows it.
    const PROVIDER_HOLD: Duration = Duration::from_secs(30);

    run_async_test(async {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "write a nine hundred word essay about bananas";
        let mock_server = setup_slow_mock_openai(
            PROVIDER_HOLD,
            include_str!("./test_data/openai_basic_response.txt"),
        )
        .await;
        let mock = &mock_server;
        let provider_request = format!(r#""{prompt}\n<info-msg>"#);

        run_acp_session(
            mock,
            vec![],
            &[],
            temp_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, session_id, updates| async move {
                let started = std::time::Instant::now();
                let answered = cx
                    .send_request(PromptRequest::new(
                        session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task();
                let cancel = async {
                    bounded(
                        "the provider receiving the prompt",
                        wait_for_provider_request(mock, &provider_request),
                    )
                    .await;
                    cx.send_notification(CancelNotification::new(session_id.clone()))
                        .expect("the client sends session/cancel");
                };
                let (response, ()) =
                    tokio::join!(bounded("session/prompt after a cancel", answered), cancel);
                let response = response.expect("a cancelled prompt is answered, not failed");

                assert!(
                    started.elapsed() < PROVIDER_HOLD / 2,
                    "premise: the cancel ended the prompt, not the provider's late answer ({:?})",
                    started.elapsed()
                );
                assert!(
                    !updates
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|n| matches!(n.update, SessionUpdate::AgentMessageChunk(_))),
                    "premise: no reply event reached the client after the cancel"
                );
                assert_eq!(
                    response.stop_reason,
                    StopReason::Cancelled,
                    "a prompt the client cancelled answers `cancelled`"
                );
            },
        )
        .await;
    });
}

/// A `session/cancel` leaves the one cancel note every surface leaves (owner
/// ruling 2026-11-17): stored once, read by the person on reload and by the
/// model on its next turn.
///
/// The provider holds its first answer far longer than the test allows, so only
/// the cancel can end that prompt, and answers every later request at once.
/// The prompt that follows the cancel is sent behind the note exactly once.
#[test]
fn test_acp_cancel_leaves_one_cancel_note() {
    use biorouter::agents::stopped_turn::TURN_STOPPED_NOTICE;
    use biorouter::conversation::message::MessageContent;
    use biorouter::session::SessionManager;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PROVIDER_HOLD: Duration = Duration::from_secs(30);

    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let first = "write a nine hundred word essay about bananas";
        let second = "just the title, then";
        let mock_server = MockServer::start().await;
        let answered = Arc::new(AtomicUsize::new(0));
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with({
                let answered = Arc::clone(&answered);
                move |req: &wiremock::Request| {
                    let body = String::from_utf8_lossy(&req.body);
                    if body.contains("Reply with only a description in four words or less") {
                        return wiremock::ResponseTemplate::new(200)
                            .insert_header("content-type", "application/json")
                            .set_body_string(include_str!(
                                "./test_data/openai_session_description.json"
                            ));
                    }
                    let response = wiremock::ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string(include_str!("./test_data/openai_basic_response.txt"));
                    if answered.fetch_add(1, Ordering::SeqCst) == 0 {
                        response.set_delay(PROVIDER_HOLD)
                    } else {
                        response
                    }
                }
            })
            .mount(&mock_server)
            .await;
        let mock = &mock_server;
        let first_request = format!(r#""{first}\n<info-msg>"#);
        let first_request = &first_request;
        let session_seen = Arc::new(Mutex::new(None::<String>));

        run_acp_session(
            mock,
            vec![],
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let session_seen = Arc::clone(&session_seen);
                move |cx, session_id, _updates| async move {
                    *session_seen.lock().unwrap() = Some(session_id.0.to_string());
                    let started = std::time::Instant::now();
                    let answered = cx
                        .send_request(PromptRequest::new(
                            session_id.clone(),
                            vec![ContentBlock::Text(TextContent::new(first))],
                        ))
                        .block_task();
                    let cancel = async {
                        bounded(
                            "the provider receiving the prompt",
                            wait_for_provider_request(mock, first_request),
                        )
                        .await;
                        cx.send_notification(CancelNotification::new(session_id.clone()))
                            .expect("the client sends session/cancel");
                    };
                    let (response, ()) =
                        tokio::join!(bounded("session/prompt after a cancel", answered), cancel);
                    let response = response.expect("a cancelled prompt is answered, not failed");
                    assert_eq!(response.stop_reason, StopReason::Cancelled);
                    assert!(
                        started.elapsed() < PROVIDER_HOLD / 2,
                        "premise: the cancel ended the prompt ({:?})",
                        started.elapsed()
                    );

                    let response = bounded(
                        "the prompt after the cancel",
                        cx.send_request(PromptRequest::new(
                            session_id.clone(),
                            vec![ContentBlock::Text(TextContent::new(second))],
                        ))
                        .block_task(),
                    )
                    .await
                    .expect("the next prompt is answered");
                    assert_eq!(response.stop_reason, StopReason::EndTurn);
                }
            },
        )
        .await;

        let requests = mock_server.received_requests().await.unwrap_or_default();
        let next = requests
            .iter()
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .find(|body| {
                body.contains(second)
                    && !body.contains("Reply with only a description in four words or less")
            })
            .expect("the provider got the prompt after the cancel");
        assert_eq!(
            next.matches(TURN_STOPPED_NOTICE).count(),
            1,
            "the next request carries the cancel note exactly once: {next}"
        );

        let session_id = session_seen.lock().unwrap().clone().expect("a session");
        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let stored = bounded("reading the chat", sm.get_session(&session_id, true))
            .await
            .unwrap()
            .conversation
            .unwrap_or_default();
        bounded("closing the store", sm.close()).await;
        let notes: Vec<_> = stored
            .messages()
            .iter()
            .filter(|message| {
                message.content.iter().any(|content| match content {
                    MessageContent::Text(text) => text.text.trim() == TURN_STOPPED_NOTICE,
                    MessageContent::SystemNotification(notice) => notice.msg == TURN_STOPPED_NOTICE,
                    _ => false,
                })
            })
            .collect();
        assert_eq!(notes.len(), 1, "one note for one cancel: {stored:#?}");
        assert!(
            notes[0].is_user_visible() && notes[0].is_agent_visible(),
            "the person and the model both read the note: {:?}",
            notes[0]
        );
        drop_mock_server(mock_server).await;
    });
}

/// The person was shown the provider's error, so the chat gets no line about it. The next
/// message must still not reach the model joined to the request that failed.
#[test]
fn test_acp_a_failed_prompt_and_the_next_message_are_two_requests() {
    use biorouter::agents::stopped_turn::TURN_CUT_OFF_NOTICE;
    use biorouter::session::SessionManager;

    const FAILS: &str = "add one line to the lab log";
    const NEXT: &str = "try again";
    const NOTE: &str = "Note from Biorouter, not from the assistant: this turn ended before it \
                        finished. No tool call was running then, and every call that ran is \
                        listed above.";

    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        // The first request finds no answer and is refused.
        let mock_server = setup_mock_openai(vec![
            (String::new(), ""),
            (
                format!(r#""{NEXT}""#),
                include_str!("./test_data/openai_basic_response.txt"),
            ),
        ])
        .await;
        let chat = Arc::new(Mutex::new(None));
        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let (cwd, chat) = (data_dir.path().to_path_buf(), chat.clone());
                move |cx, _updates| async move {
                    let new = NewSessionRequest::new(cwd);
                    let opened = bounded("session/new", cx.send_request(new).block_task())
                        .await
                        .unwrap();
                    *chat.lock().unwrap() = Some(opened.session_id.to_string());
                    for words in [FAILS, NEXT] {
                        let words = vec![ContentBlock::Text(TextContent::new(words))];
                        let prompt = PromptRequest::new(opened.session_id.clone(), words);
                        bounded("session/prompt", cx.send_request(prompt).block_task())
                            .await
                            .unwrap();
                    }
                }
            },
        )
        .await;

        let requests = mock_server.received_requests().await.unwrap_or_default();
        let last: serde_json::Value = requests
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .rfind(|body: &serde_json::Value| body["tools"].is_array())
            .unwrap();
        // Behind the instructions: the request that failed, the note, and the message.
        let messages = &last["messages"].as_array().unwrap()[1..];
        let sides: Vec<&str> = messages
            .iter()
            .filter_map(|message| message["role"].as_str())
            .collect();
        assert_eq!(sides, ["user", "assistant", "user"], "{messages:#?}");
        assert_eq!(messages[1]["content"], NOTE);
        assert_eq!(messages[2]["content"], NEXT);

        let id = chat.lock().unwrap().take().unwrap();
        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let stored = bounded("reading the chat", sm.get_session(&id, true))
            .await
            .unwrap();
        bounded("closing the store", sm.close()).await;
        for row in stored.conversation.unwrap_or_default().messages() {
            let text = row.as_concat_text();
            assert_ne!(text, TURN_CUT_OFF_NOTICE, "Biorouter did not stop");
            assert!(text != NOTE || !row.is_user_visible());
        }
        drop_mock_server(mock_server).await;
    });
}

/// W1-08: `session/new` opens the chat in the folder the client names.
///
/// ACP requires `cwd` to be an absolute path. The handler used to ignore it and
/// open every new chat in the folder `biorouter acp` was started in, so an
/// editor's shell and file tools ran outside its project. A cwd that is not an
/// absolute path to an existing folder is refused without failing the request:
/// the chat opens in the server's own folder, as before.
#[test]
fn test_acp_new_session_uses_the_client_cwd() {
    use biorouter::session::SessionManager;

    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let work_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(Vec::new()).await;
        let requested = vec![
            work_dir.path().to_path_buf(),
            PathBuf::from("relative/project"),
            work_dir.path().join("no-such-folder"),
        ];

        let ids = Arc::new(Mutex::new(Vec::new()));
        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            {
                let ids = ids.clone();
                let requested = requested.clone();
                move |cx, _updates| async move {
                    for cwd in requested {
                        let step = format!("session/new in {}", cwd.display());
                        let session = bounded(
                            &step,
                            cx.send_request(NewSessionRequest::new(cwd)).block_task(),
                        )
                        .await
                        .unwrap_or_else(|e| panic!("{step} failed: {e}"));
                        ids.lock().unwrap().push(session.session_id.0.to_string());
                    }
                }
            },
        )
        .await;

        let ids = ids.lock().unwrap().clone();
        assert_eq!(ids.len(), requested.len(), "every session/new was answered");
        let sm = SessionManager::new(data_dir.path().to_path_buf());
        let dirs = bounded("reading the new chats", async {
            let mut dirs = Vec::new();
            for id in &ids {
                dirs.push(sm.get_session(id, false).await.unwrap().working_dir);
            }
            dirs
        })
        .await;
        bounded("closing the store that read the chats", sm.close()).await;

        let process_dir = std::env::current_dir().unwrap();
        assert_eq!(
            dirs[0],
            work_dir.path(),
            "session/new opens the chat in the folder the client named"
        );
        assert_eq!(
            dirs[1], process_dir,
            "a relative cwd is refused, and the chat opens in the server's own folder"
        );
        assert_eq!(
            dirs[2], process_dir,
            "a folder that does not exist is refused the same way"
        );
        drop_mock_server(mock_server).await;
    });
}

/// W1-17: `initialize` names the agent, so an editor can show which agent and
/// which version it is talking to.
#[test]
fn test_acp_initialize_reports_agent_info() {
    run_async_test(async {
        let data_dir = tempfile::tempdir().unwrap();
        let mock_server = setup_mock_openai(Vec::new()).await;

        run_acp_client(
            &mock_server,
            &[],
            data_dir.path(),
            BioRouterMode::Auto,
            None,
            |cx, _updates| async move {
                let initialized = bounded(
                    "initialize",
                    cx.send_request(InitializeRequest::new(ProtocolVersion::LATEST))
                        .block_task(),
                )
                .await
                .expect("initialize is answered");
                let info = initialized
                    .agent_info
                    .expect("initialize reports agentInfo");
                assert_eq!(info.name, "biorouter");
                assert_eq!(info.title.as_deref(), Some("Biorouter"));
                assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
            },
        )
        .await;
    });
}

async fn wait_for(updates: &Arc<Mutex<Vec<SessionNotification>>>, expected: &SessionUpdate) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut context = String::new();

    loop {
        let matched = {
            let guard = updates.lock().unwrap();
            context.clear();

            match expected {
                SessionUpdate::AgentMessageChunk(chunk) => {
                    let expected_text = match &chunk.content {
                        ContentBlock::Text(t) => &t.text,
                        other => panic!("wait_for: unhandled content {:?}", other),
                    };
                    for n in guard.iter() {
                        if let SessionUpdate::AgentMessageChunk(c) = &n.update {
                            if let ContentBlock::Text(t) = &c.content {
                                if t.text.is_empty() {
                                    context.clear();
                                } else {
                                    context.push_str(&t.text);
                                }
                            }
                        }
                    }
                    context.contains(expected_text)
                }
                SessionUpdate::UserMessageChunk(chunk) => {
                    let expected_text = match &chunk.content {
                        ContentBlock::Text(t) => &t.text,
                        other => panic!("wait_for: unhandled content {:?}", other),
                    };
                    for n in guard.iter() {
                        if let SessionUpdate::UserMessageChunk(c) = &n.update {
                            if let ContentBlock::Text(t) = &c.content {
                                context.push_str(&t.text);
                            }
                        }
                    }
                    context.contains(expected_text)
                }
                SessionUpdate::ToolCallUpdate(expected_update) => {
                    for n in guard.iter() {
                        if let SessionUpdate::ToolCallUpdate(u) = &n.update {
                            context.push_str(&format!("{:?}\n", u));
                            if u.fields.status == expected_update.fields.status {
                                return;
                            }
                        }
                    }
                    false
                }
                other => panic!("wait_for: unhandled update {:?}", other),
            }
        };

        if matched {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("Timeout waiting for {:?}\n\n{}", expected, context);
        }
        tokio::task::yield_now().await;
    }
}

async fn wait_for_command(updates: &Arc<Mutex<Vec<SessionNotification>>>, name: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let found = updates.lock().unwrap().iter().any(|notification| {
            matches!(
                &notification.update,
                SessionUpdate::AvailableCommandsUpdate(update)
                    if update.available_commands.iter().any(|command| command.name == name)
            )
        });
        if found {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "ACP session did not advertise {name}"
        );
        tokio::task::yield_now().await;
    }
}

async fn spawn_server_in_process(
    mock_server: &MockServer,
    builtins: &[&str],
    data_root: &Path,
    biorouter_mode: BioRouterMode,
) -> (
    tokio::io::DuplexStream,
    tokio::io::DuplexStream,
    tokio::task::JoinHandle<Result<(), String>>,
) {
    let api_client = ApiClient::new(
        mock_server.uri(),
        AuthMethod::BearerToken("test-key".to_string()),
    )
    .unwrap();
    let model_config = ModelConfig::new("gpt-5-nano").unwrap();
    let provider = OpenAiProvider::new(api_client, model_config);

    let config = BioRouterAcpConfig {
        provider: Arc::new(provider),
        builtins: builtins.iter().map(|s| s.to_string()).collect(),
        work_dir: data_root.to_path_buf(),
        data_dir: data_root.to_path_buf(),
        config_dir: data_root.to_path_buf(),
        biorouter_mode,
        extensions: vec![],
    };

    let (client_read, server_write) = tokio::io::duplex(64 * 1024);
    let (server_read, client_write) = tokio::io::duplex(64 * 1024);

    let agent = Arc::new(BioRouterAcpAgent::with_config(config).await.unwrap());
    let handle = tokio::spawn(async move {
        serve(agent, server_read.compat(), server_write.compat_write())
            .await
            .map_err(|e| format!("{e:#}"))
    });

    (client_read, client_write, handle)
}

/// Connect one ACP client to a freshly spawned in-process server and run `test_fn`
/// after the `initialize` handshake. The caller decides whether to create a new
/// session or load an existing one, so a test can simulate a client restart by
/// calling this twice against the same `data_root`.
///
/// The server only stops when the client hangs up, so a server that stops first
/// has dropped the connection, and a request it never answered would leave the
/// client waiting forever: the run fails at once with the server's own error.
/// The whole run is also bounded by [`CLIENT_RUN_LIMIT`].
async fn run_acp_client<F, Fut>(
    mock_server: &MockServer,
    builtins: &[&str],
    data_root: &Path,
    mode: BioRouterMode,
    select: Option<PermissionOptionKind>,
    test_fn: F,
) where
    F: FnOnce(JrConnectionCx<ClientToAgent>, Arc<Mutex<Vec<SessionNotification>>>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let run = async {
        let (client_read, client_write, server) =
            spawn_server_in_process(mock_server, builtins, data_root, mode).await;
        let client = run_acp_client_on(client_read, client_write, mode, select, test_fn);
        tokio::select! {
            () = client => {}
            ended = server => panic!(
                "the ACP server stopped before the client finished, so a request may never be answered: {ended:?}"
            ),
        }
    };
    if tokio::time::timeout(CLIENT_RUN_LIMIT, run).await.is_err() {
        panic!("the ACP client run did not finish within {CLIENT_RUN_LIMIT:?}");
    }
}

async fn run_acp_client_on<F, Fut>(
    client_read: tokio::io::DuplexStream,
    client_write: tokio::io::DuplexStream,
    mode: BioRouterMode,
    select: Option<PermissionOptionKind>,
    test_fn: F,
) where
    F: FnOnce(JrConnectionCx<ClientToAgent>, Arc<Mutex<Vec<SessionNotification>>>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let updates = Arc::new(Mutex::new(Vec::new()));

    let permissions = Arc::new(Mutex::new(Vec::new()));
    let observed_permissions = Arc::clone(&permissions);
    let transport = sacp::ByteStreams::new(client_write.compat_write(), client_read.compat());

    ClientToAgent::builder()
        .on_receive_notification(
            {
                let updates = updates.clone();
                async move |notification: SessionNotification, _cx| {
                    updates.lock().unwrap().push(notification);
                    Ok(())
                }
            },
            sacp::on_receive_notification!(),
        )
        .on_receive_request(
            async move |req: RequestPermissionRequest, request_cx, _connection_cx| {
                observed_permissions
                    .lock()
                    .unwrap()
                    .push((req.session_id.clone(), req.tool_call.tool_call_id.clone()));
                let response = match select {
                    Some(kind) => {
                        let id = req
                            .options
                            .iter()
                            .find(|o| o.kind == kind)
                            .unwrap()
                            .option_id
                            .clone();
                        RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                            SelectedPermissionOutcome::new(id),
                        ))
                    }
                    None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
                };
                request_cx.respond(response)
            },
            sacp::on_receive_request!(),
        )
        .connect_to(transport)
        .unwrap()
        .run_until({
            let updates = updates.clone();
            move |cx: JrConnectionCx<ClientToAgent>| async move {
                let initialized = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::LATEST))
                    .block_task()
                    .await
                    .unwrap();
                assert!(!initialized.agent_capabilities.prompt_capabilities.audio);

                test_fn(cx.clone(), updates).await;
                Ok(())
            }
        })
        .await
        .unwrap();

    if mode != BioRouterMode::Approve {
        return;
    }
    let permissions = permissions.lock().unwrap();
    assert!(
        !permissions.is_empty(),
        "the fixture must prompt for its tool call"
    );
    let updates = updates.lock().unwrap();
    for (session, id) in permissions.iter() {
        let mut in_session = updates.iter().filter(|n| n.session_id == *session);
        assert!(
            in_session.any(|n| matches!(&n.update, SessionUpdate::ToolCall(call)
            if call.tool_call_id == *id)),
            "permission must identify the pending provider call"
        );
        assert!(
            in_session.any(|n| matches!(&n.update, SessionUpdate::ToolCallUpdate(call)
            if call.tool_call_id == *id)),
            "permission must correlate with the provider result"
        );
    }
}

async fn run_acp_session<F, Fut>(
    mock_server: &MockServer,
    mcp_servers: Vec<McpServer>,
    builtins: &[&str],
    data_root: &Path,
    mode: BioRouterMode,
    select: Option<PermissionOptionKind>,
    test_fn: F,
) where
    F: FnOnce(
        JrConnectionCx<ClientToAgent>,
        sacp::schema::SessionId,
        Arc<Mutex<Vec<SessionNotification>>>,
    ) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let work_dir = tempfile::tempdir().unwrap();

    run_acp_client(
        mock_server,
        builtins,
        data_root,
        mode,
        select,
        move |cx, updates| async move {
            let session = cx
                .send_request(NewSessionRequest::new(work_dir.path()).mcp_servers(mcp_servers))
                .block_task()
                .await
                .unwrap();

            test_fn(cx.clone(), session.session_id, updates).await;
        },
    )
    .await;
}

#[test_case(Some(PermissionOptionKind::AllowAlways), ToolCallStatus::Completed, "user:\n  always_allow:\n  - lookup__get_code\n  ask_before: []\n  never_allow: []\n"; "allow_always")]
#[test_case(Some(PermissionOptionKind::AllowOnce), ToolCallStatus::Completed, ""; "allow_once")]
#[test_case(Some(PermissionOptionKind::RejectAlways), ToolCallStatus::Failed, "user:\n  always_allow: []\n  ask_before: []\n  never_allow:\n  - lookup__get_code\n"; "reject_always")]
#[test_case(Some(PermissionOptionKind::RejectOnce), ToolCallStatus::Failed, ""; "reject_once")]
#[test_case(None, ToolCallStatus::Failed, ""; "cancelled")]
fn test_permission_persistence(
    kind: Option<PermissionOptionKind>,
    expected_status: ToolCallStatus,
    expected_yaml: &str,
) {
    run_async_test(async move {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompt = "Use the get_code tool and output only its result.";
        let (mcp_url, _handle) = spawn_mcp_http_server().await;

        let mock_server = setup_mock_openai(vec![
            (
                format!(r#""{prompt}\n<info-msg>"#),
                include_str!("./test_data/openai_tool_call_response.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("./test_data/openai_tool_result_response.txt"),
            ),
        ])
        .await;

        run_acp_session(
            &mock_server,
            vec![McpServer::Http(McpServerHttp::new("lookup", mcp_url))],
            &[],
            temp_dir.path(),
            BioRouterMode::Approve,
            kind,
            |cx, session_id, updates| async move {
                cx.send_request(PromptRequest::new(
                    session_id,
                    vec![ContentBlock::Text(TextContent::new(prompt))],
                ))
                .block_task()
                .await
                .unwrap();
                wait_for(
                    &updates,
                    &SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                        ToolCallId::new(""),
                        ToolCallUpdateFields::new().status(Some(expected_status)),
                    )),
                )
                .await;
            },
        )
        .await;

        assert_eq!(
            fs::read_to_string(temp_dir.path().join("permission.yaml")).unwrap_or_default(),
            expected_yaml
        );
    });
}
