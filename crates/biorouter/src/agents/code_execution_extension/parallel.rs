use super::*;
use crate::agents::tool_dispatch_limits;
use boa_engine::object::builtins::JsArray;
use std::future::Future;
use std::path::PathBuf;

pub(super) const REQUEST: &str = ":parallel";
const MAX_CALLS: u64 = 16;

thread_local! {
    static BINDINGS: std::cell::RefCell<Vec<(JsObject, String)>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

pub(super) fn remember_binding(binding: JsObject, name: &str) {
    BINDINGS.with_borrow_mut(|bindings| bindings.push((binding, name.to_owned())));
}

pub(super) fn clear_bindings() {
    BINDINGS.with_borrow_mut(Vec::clear);
}

fn binding_name(binding: &JsValue) -> Option<String> {
    let binding = binding.as_object()?;
    BINDINGS.with_borrow(|bindings| {
        bindings
            .iter()
            .find(|(candidate, _)| JsObject::equals(candidate, &binding))
            .map(|(_, name)| name.clone())
    })
}

fn array(value: Option<JsValue>, message: &'static str) -> JsResult<JsArray> {
    value
        .and_then(|value| value.as_object())
        .and_then(|object| JsArray::from_object(object).ok())
        .ok_or_else(|| JsNativeError::typ().with_message(message).into())
}

pub(super) fn register(ctx: &mut Context) -> JsResult<()> {
    ctx.register_global_callable(
        js_string!("parallel"),
        1,
        NativeFunction::from_copy_closure(|_this, args, ctx| {
            let batch = array(args.first().cloned(), "parallel expects an array of calls")?;
            let count = batch.length(ctx)?;
            if count > MAX_CALLS {
                return Err(JsNativeError::range()
                    .with_message(format!("parallel accepts at most {MAX_CALLS} calls"))
                    .into());
            }
            let mut calls = Vec::with_capacity(count as usize);
            for index in 0..count as u32 {
                let pair = array(
                    Some(batch.get(index, ctx)?),
                    "expected [toolFunction, args]",
                )?;
                if pair.length(ctx)? != 2 {
                    return Err(JsNativeError::typ()
                        .with_message("expected [toolFunction, args]")
                        .into());
                }
                let tool = binding_name(&pair.get(0, ctx)?).ok_or_else(|| {
                    JsNativeError::typ().with_message("parallel requires an imported tool function")
                })?;
                let arguments = super::tool_arguments(&pair.get(1, ctx)?, ctx)?;
                calls.push(Call { tool, arguments });
            }
            let payload = serde_json::to_string(&calls)
                .map_err(|error| JsNativeError::error().with_message(error.to_string()))?;
            let encoded =
                request_from_handler(REQUEST, payload).map_err(|error| error.into_js_error(ctx))?;
            let results: Vec<Answer> = serde_json::from_str(&encoded)
                .map_err(|error| JsNativeError::error().with_message(error.to_string()))?;
            let mut values = Vec::with_capacity(results.len());
            for result in results {
                let object = JsObject::with_null_proto();
                match result {
                    Answer::Ok(value) => {
                        object.create_data_property_or_throw(js_string!("ok"), true, ctx)?;
                        let value = parse_result_to_js(&value, ctx);
                        object.create_data_property_or_throw(js_string!("value"), value, ctx)?;
                    }
                    Answer::Error { kind, message } => {
                        object.create_data_property_or_throw(js_string!("ok"), false, ctx)?;
                        let error = JsValue::from_json(
                            &serde_json::json!({ "kind": kind, "message": message }),
                            ctx,
                        )?;
                        object.create_data_property_or_throw(js_string!("error"), error, ctx)?;
                    }
                }
                values.push(JsValue::from(object));
            }
            Ok(JsArray::from_iter(values, ctx).into())
        }),
    )
}

#[derive(Serialize, Deserialize)]
struct Call {
    tool: String,
    arguments: String,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Ok(String),
    Error { kind: String, message: String },
}

impl Answer {
    fn error(kind: &str, message: String) -> Self {
        Self::Error {
            kind: kind.to_owned(),
            message,
        }
    }
}

#[derive(Default)]
pub(super) struct DispatchContext {
    tools: BTreeMap<String, bool>,
    working_dir: PathBuf,
}

impl DispatchContext {
    pub(super) async fn new(
        catalogue: &[McpTool],
        sessions: &crate::session::SessionManager,
        session_id: &str,
    ) -> Self {
        let tools = catalogue
            .iter()
            .map(|tool| {
                let read_only = tool
                    .annotations
                    .as_ref()
                    .and_then(|annotations| annotations.read_only_hint)
                    == Some(true);
                (tool.name.to_string(), read_only)
            })
            .collect();
        let working_dir = sessions
            .get_session(session_id, false)
            .await
            .map(|session| session.working_dir)
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());
        Self { tools, working_dir }
    }

    pub(super) async fn serve(
        &self,
        parts: watch::WatchRequestParts<'_>,
        payload: &str,
        used_calls: &mut usize,
    ) -> Option<Result<String, ScriptFailure>> {
        let calls: Vec<Call> = match serde_json::from_str(payload) {
            Ok(calls) => calls,
            Err(error) => return Some(Err(format!("parallel: {error}").into())),
        };
        if calls.len() as u64 > MAX_CALLS {
            return Some(Err(
                format!("parallel accepts at most {MAX_CALLS} calls").into()
            ));
        }

        let permit = parts
            .judge
            .and_then(|judge| judge.gate.parked_permit_handle());
        let turn = parts.turn;
        let work = async {
            let mut admitted = Vec::with_capacity(calls.len());
            for mut call in calls {
                if turn.is_cancelled() {
                    return None;
                }
                *used_calls += 1;
                let classification = self.tools.get(&call.tool).copied();
                let verdict = if *used_calls > MAX_JS_TOOL_CALLS {
                    Err(PreDispatchRefusal {
                        kind: "call_limit",
                        user_note: None,
                        error: format!(
                            "JavaScript exceeded the {MAX_JS_TOOL_CALLS} tool-call limit"
                        ),
                    })
                } else if classification.is_none() {
                    Err(PreDispatchRefusal {
                        kind: "not_found",
                        user_note: None,
                        error: "parallel requires an imported tool function".to_owned(),
                    })
                } else {
                    CodeExecutionClient::admit_sub_call(
                        parts.session_id,
                        parts.cap,
                        parts.judge,
                        &call.tool,
                        &call.arguments,
                        parts.extension_manager,
                        parts.turn,
                    )
                    .await
                };
                let outcome = match verdict {
                    Ok(arguments) => {
                        call.arguments = arguments;
                        Ok(call)
                    }
                    Err(refusal) => {
                        CodeExecutionClient::record_refusal(
                            parts.collected,
                            &call.tool,
                            &call.arguments,
                            refusal.kind,
                            refusal.user_note,
                        )
                        .await;
                        Err(Answer::error(refusal.kind, refusal.error))
                    }
                };
                admitted.push((classification == Some(true), outcome));
            }

            let dispatch = |outcome| self.dispatch(&parts, outcome);
            let results = run_batch(turn, permit, admitted, dispatch).await?;
            Some(serde_json::to_string(&results).map_err(|error| error.to_string().into()))
        };
        until_stop(turn, work).await.flatten()
    }

    async fn dispatch(
        &self,
        parts: &watch::WatchRequestParts<'_>,
        outcome: Result<Call, Answer>,
    ) -> Answer {
        let call = match outcome {
            Ok(call) => call,
            Err(answer) => return answer,
        };
        let arguments: Option<JsonObject> = serde_json::from_str(&call.arguments).ok();
        let result =
            dispatch_with_permit(&call.tool, arguments.as_ref(), &self.working_dir, async {
                if parts.turn.is_cancelled() {
                    return Err("Stopped".to_owned().into());
                }
                CodeExecutionClient::dispatch_and_record(
                    parts.session_id,
                    parts.cap,
                    &call.tool,
                    &call.arguments,
                    parts.extension_manager,
                    parts.collected,
                    parts.turn,
                    PacingMode::DelayQuietly,
                )
                .await
                .0
            })
            .await;

        match result {
            Ok(value) => Answer::Ok(value),
            Err(error) => Answer::error(
                error
                    .provenance
                    .map_or("tool_failure", |error| error.kind.as_str()),
                error.message,
            ),
        }
    }
}

async fn dispatch_with_permit<F: Future>(
    tool: &str,
    arguments: Option<&JsonObject>,
    working_dir: &std::path::Path,
    work: F,
) -> F::Output {
    let guard = tool_dispatch_limits::acquire(tool, arguments, working_dir).await;
    tool_dispatch_limits::with_parking_handle(Some(guard.parking_handle()), work).await
}

async fn run_batch<T, O, F, Work>(
    turn: &CancellationToken,
    permit: Option<tool_dispatch_limits::DispatchPermitHandle>,
    calls: Vec<(bool, T)>,
    dispatch: F,
) -> Option<Vec<O>>
where
    F: Fn(T) -> Work,
    Work: Future<Output = O>,
{
    let work = run_in_groups(turn, calls, dispatch);
    match permit {
        Some(permit) => permit.while_parked(work).await,
        None => work.await,
    }
}

async fn until_stop<F: Future>(turn: &CancellationToken, work: F) -> Option<F::Output> {
    tokio::select! {
        biased;
        () = turn.cancelled() => None,
        answer = work => Some(answer),
    }
}

async fn run_in_groups<T, O, F, Work>(
    turn: &CancellationToken,
    calls: Vec<(bool, T)>,
    dispatch: F,
) -> Option<Vec<O>>
where
    F: Fn(T) -> Work,
    Work: Future<Output = O>,
{
    let mut results = Vec::with_capacity(calls.len());
    let mut calls = calls.into_iter().peekable();
    while let Some((read_only, call)) = calls.next() {
        if turn.is_cancelled() {
            return None;
        }
        if !read_only {
            results.push(dispatch(call).await);
            continue;
        }
        let reads = std::iter::once(call).chain(std::iter::from_fn(|| {
            calls
                .next_if(|(read_only, _)| *read_only)
                .map(|(_, call)| call)
        }));
        results.extend(futures::future::join_all(reads.map(&dispatch)).await);
    }
    (!turn.is_cancelled()).then_some(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_rejects_more_than_16_calls() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let error = super::super::run_js_module(
            "parallel(Array.from({ length: 17 }, () => []));",
            &[],
            sender,
        )
        .expect_err("the batch exceeds the call limit");
        assert!(error.contains("parallel accepts at most 16 calls"));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn parallel_only_accepts_genuine_imported_bindings() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let error = super::super::run_js_module("parallel([[() => null, {}]]);", &[], sender)
            .expect_err("anonymous functions have no tool identity");
        assert!(error.contains("requires an imported tool function"));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn parallel_preserves_tool_identity_and_returns_typed_results() {
        let (sender, mut receiver) = mpsc::unbounded_channel::<ToolCallRequest>();
        let host = std::thread::spawn(move || {
            let (name, payload, respond) = receiver.blocking_recv().unwrap();
            assert_eq!(name, REQUEST);
            let calls: Vec<Call> = serde_json::from_str(&payload).unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].tool, "fixture__fixture");
            assert_eq!(calls[0].arguments, r#"{"id":1}"#);
            assert_eq!(calls[1].arguments, r#"{"id":2}"#);
            let results = [
                Answer::Ok(r#"{"rows":[1]}"#.to_owned()),
                Answer::error("permission_denied", "This call was denied.".to_owned()),
            ];
            respond
                .send(Ok(serde_json::to_string(&results).unwrap()))
                .unwrap();
        });
        let result = super::super::run_js_module(
            r#"import { fixture as lookup } from "fixture";
record_result(parallel([[lookup, {id: 1}], [lookup, {id: 2}]]));"#,
            &[ToolInfo {
                server_name: "fixture".to_owned(),
                tool_name: "fixture".to_owned(),
                full_name: "fixture__fixture".to_owned(),
                description: String::new(),
                params: Vec::new(),
                return_type: "string | object".to_owned(),
                param_docs: BTreeMap::new(),
            }],
            sender,
        )
        .unwrap();
        host.join().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&result).unwrap(),
            serde_json::json!([
                {"ok": true, "value": {"rows": [1]}},
                {"ok": false, "error": {"kind": "permission_denied", "message": "This call was denied."}},
            ]),
        );
    }

    #[tokio::test]
    async fn parallel_admits_every_call_through_admit_sub_call() {
        let name = "a2ui__present_surface";
        let dispatcher = DispatchContext {
            tools: BTreeMap::from([(name.to_owned(), false)]),
            ..Default::default()
        };
        let parts = watch::WatchRequestParts {
            session_id: "fixture",
            cap: crate::privacy::CallCapability::for_test_restricted(),
            judge: None,
            extension_manager: None,
            collected: &Arc::new(Mutex::new(CollectedArtifacts::default())),
            turn: &CancellationToken::new(),
        };
        let payload = serde_json::to_string(&vec![
            Call {
                tool: name.to_owned(),
                arguments: r#"{"wait":true}"#.to_owned(),
            },
            Call {
                tool: name.to_owned(),
                arguments: "{}".to_owned(),
            },
        ])
        .unwrap();
        let mut used = MAX_JS_TOOL_CALLS - 1;
        let answer = dispatcher
            .serve(parts, &payload, &mut used)
            .await
            .unwrap()
            .unwrap();
        let results: Vec<Answer> = serde_json::from_str(&answer).unwrap();
        assert_eq!(used, MAX_JS_TOOL_CALLS + 1);
        assert!(matches!(&results[0], Answer::Error { kind, .. } if kind == WAIT_IN_SCRIPT));
        assert!(matches!(&results[1], Answer::Error { kind, .. } if kind == "call_limit"));
    }

    #[tokio::test]
    async fn parallel_runs_read_only_calls_concurrently_and_in_order() {
        let barrier = tokio::sync::Barrier::new(2);
        let barrier = &barrier;
        let outputs = tokio::time::timeout(
            Duration::from_secs(2),
            run_in_groups(
                &CancellationToken::new(),
                vec![(true, 0), (true, 1), (false, 2), (true, 3)],
                |index| async move {
                    if index < 2 {
                        barrier.wait().await;
                    }
                    index
                },
            ),
        )
        .await
        .expect("the first group must start both reads");
        assert_eq!(outputs, Some(vec![0, 1, 2, 3]));
    }

    #[tokio::test]
    async fn parallel_never_exceeds_the_dispatch_cap_and_parks_the_script_permit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let semaphore = Arc::new(tokio::sync::Semaphore::new(2));
        let live = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let work = tool_dispatch_limits::with_test_dispatch_limit(semaphore.clone(), async {
            let path = std::path::Path::new(".");
            let script = tool_dispatch_limits::acquire("execute_code", None, path).await;
            let values = run_batch(
                &CancellationToken::new(),
                Some(script.parking_handle()),
                vec![(true, ()); 4],
                |()| {
                    dispatch_with_permit("fixture__read", None, path, async {
                        let current = live.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(current, Ordering::SeqCst);
                        tokio::task::yield_now().await;
                        live.fetch_sub(1, Ordering::SeqCst);
                    })
                },
            )
            .await;
            assert_eq!(values.unwrap().len(), 4);
            assert_eq!(peak.load(Ordering::SeqCst), 2);
            assert_eq!(semaphore.available_permits(), 1);
        });
        tokio::time::timeout(Duration::from_secs(2), work)
            .await
            .expect("the script must hand back its permit then take it again");
        assert_eq!(semaphore.available_permits(), 2);
    }

    #[tokio::test]
    async fn parallel_a_paced_call_parks_its_own_permit() {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let work = tool_dispatch_limits::with_test_dispatch_limit(semaphore.clone(), async {
            let path = std::path::Path::new(".");
            let script = tool_dispatch_limits::acquire("execute_code", None, path).await;
            let values = run_batch(
                &CancellationToken::new(),
                Some(script.parking_handle()),
                vec![(true, ())],
                |()| {
                    dispatch_with_permit("fixture__read", None, path, async {
                        assert_eq!(semaphore.available_permits(), 0);
                        tool_dispatch_limits::park(async {
                            assert_eq!(semaphore.available_permits(), 1);
                        })
                        .await;
                        assert_eq!(semaphore.available_permits(), 0);
                    })
                },
            )
            .await;
            assert_eq!(values.unwrap().len(), 1);
            assert_eq!(semaphore.available_permits(), 0);
        });
        tokio::time::timeout(Duration::from_secs(2), work)
            .await
            .expect("pacing must hand back each nested dispatch permit");
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[tokio::test]
    async fn parallel_stop_cancels_every_call() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Running<'a>(&'a AtomicUsize);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        let turn = CancellationToken::new();
        let live = AtomicUsize::new(0);
        let barrier = tokio::sync::Barrier::new(3);
        let dispatch = |()| async {
            live.fetch_add(1, Ordering::SeqCst);
            let _running = Running(&live);
            barrier.wait().await;
            std::future::pending::<()>().await;
        };
        let stop = async {
            barrier.wait().await;
            assert_eq!(live.load(Ordering::SeqCst), 2);
            turn.cancel();
        };
        let (results, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                until_stop(&turn, run_in_groups(&turn, vec![(true, ()); 2], dispatch)),
                stop
            )
        })
        .await
        .expect("Stop must end a batch with two active calls");
        assert_eq!(results, None);
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stop_between_ready_groups_prevents_the_next_write() {
        let turn = CancellationToken::new();
        let results = run_in_groups(&turn, vec![(true, 0), (false, 1)], |index| {
            let turn = &turn;
            async move {
                assert_eq!(index, 0, "the write must not start after Stop");
                turn.cancel();
            }
        })
        .await;
        assert_eq!(results, None);
    }

    #[tokio::test]
    async fn parallel_runs_other_tools_alone_in_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let stage = AtomicUsize::new(0);
        let stage = &stage;
        let results = run_in_groups(
            &CancellationToken::new(),
            vec![(true, 0), (true, 1), (false, 2), (true, 3)],
            |index| async move {
                if index < 2 {
                    tokio::task::yield_now().await;
                    stage.fetch_add(1, Ordering::SeqCst);
                } else {
                    assert_eq!(stage.fetch_add(1, Ordering::SeqCst), index);
                    tokio::task::yield_now().await;
                }
            },
        )
        .await;
        assert!(results.is_some());
        assert_eq!(stage.load(Ordering::SeqCst), 4);
    }
}
