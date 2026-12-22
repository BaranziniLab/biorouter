biorouter::sandbox_this_test_binary!();

use biorouter::agents::bug_report::evidence::{
    failures_in, nested_failures_in, operation_failures_in,
};
use biorouter::agents::mistakes::{MistakeConfig, MistakeTracker};
use biorouter::agents::tool_errors::{self, ToolErrorKind};
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::Message;
use biorouter::conversation::Conversation;
use biorouter::tool_inspection::{InspectionAction, InspectionResult, ToolInspector};
use biorouter::tool_monitor::{
    failure_loop_nudge, stopped_inner_tools, tool_outcome, tool_outcomes_since_last_progress,
    FailureLoopConfig, RepetitionInspector, StopCause, StoppedInnerTool,
    FAILURE_LOOP_HARD_FINDING_ID,
};
use rmcp::model::{CallToolRequestParams, CallToolResult, Content, Meta};
use serde_json::{json, Value};

fn nested_result(records: Value) -> CallToolResult {
    let mut result = CallToolResult::success(vec![Content::text(
        "Result: {\"caught\":true,\"message\":\"nested failure was handled\"}",
    )]);
    result.meta = Some(Meta(
        json!({"biorouter/tool-calls": records})
            .as_object()
            .unwrap()
            .clone(),
    ));
    result
}

fn typed_failure() -> Value {
    json!({
        "tool": "fixture__query_job_status", "args": "{\"job_id\":\"missing\"}",
        "status": "error", "error": "404 permission denied; retry later",
        "failure": {"kind": "timeout", "retryable": false}
    })
}

fn request(id: &str, name: &str) -> Message {
    Message::assistant().with_tool_request(
        id,
        Ok(CallToolRequestParams {
            task: None,
            name: name.to_string().into(),
            arguments: Some(json!({"code": format!("try {{ status({id:?}) }} catch (e) {{ record_result(e) }}")}).as_object().unwrap().clone()),
            meta: None,
        }),
    )
}

fn conversation(name: &str, result: CallToolResult) -> Conversation {
    let original = Conversation::new_unvalidated(vec![
        request("script", name),
        Message::user().with_tool_response("script", Ok(result)),
    ]);
    serde_json::from_str(&serde_json::to_string(&original).unwrap()).unwrap()
}

#[test]
fn caught_failure_survives_reload_without_changing_outer_or_operation_counts() {
    for name in ["code_execution__execute_code", "execute_code"] {
        let result = nested_result(json!([typed_failure()]));
        assert_ne!(result.is_error, Some(true));
        assert!(tool_errors::classify(&Ok(result.clone())).is_none());
        let transcript = conversation(name, result.clone());
        let (failures, failed_outer, calls, _) = failures_in(&transcript);
        assert_eq!(calls, 1);
        assert_eq!(failed_outer, 0);
        assert!(operation_failures_in(&transcript).is_empty());
        assert_eq!(nested_failures_in(&transcript).len(), 1);
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0].tool_name.as_deref(),
            Some("fixture__query_job_status")
        );
        assert_eq!(failures[0].kind, ToolErrorKind::Timeout);
        assert!(!failures[0].retryable);
        let outcome = tool_outcome(name, &Ok(result));
        assert_eq!(outcome.tool_name, name);
        assert_eq!(outcome.kind, Some(ToolErrorKind::Timeout));
        assert!(!outcome.retryable());
        assert!(outcome.failure.is_some());
    }
}

#[test]
fn old_persisted_telemetry_is_recognized_only_from_the_actual_builtin_call() {
    let result = nested_result(json!([
        {"tool":"fixture__query_job_capacity","args":"{}","status":"ok","result_bytes":57},
        {"tool":"fixture__query_job_status","args":"{}","status":"error","error":"Unknown job ID."}
    ]));
    let failures = nested_failures_in(&conversation(
        "code_execution__execute_code",
        result.clone(),
    ));
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].message, "Unknown job ID.");
    for external in ["fixture__execute_code", "external__read_json"] {
        let transcript = conversation(external, result.clone());
        assert!(failures_in(&transcript).0.is_empty());
        assert!(tool_outcome(external, &Ok(result.clone()))
            .failure
            .is_none());
    }
}

#[test]
fn uncaught_errors_and_failed_job_operations_are_not_counted_again_as_caught_calls() {
    let mut uncaught = nested_result(json!([typed_failure()]));
    uncaught.is_error = Some(true);
    let transcript = conversation("code_execution__execute_code", uncaught);
    assert_eq!(failures_in(&transcript).1, 1);
    assert_eq!(failures_in(&transcript).0.len(), 1);
    assert!(nested_failures_in(&transcript).is_empty());

    for status in ["ok", "error"] {
        let mut record = typed_failure();
        record["status"] = json!(status);
        record["operation"] = json!({"version":1,"id":"fixture-job","status":"failed"});
        let transcript = conversation(
            "code_execution__execute_code",
            nested_result(json!([record])),
        );
        assert_eq!(operation_failures_in(&transcript).len(), 1);
        assert!(nested_failures_in(&transcript).is_empty());
        assert_eq!(failures_in(&transcript).0.len(), 1);
        assert_eq!(failures_in(&transcript).1, 0);
    }
}

#[test]
fn success_prose_and_malformed_typed_provenance_cannot_invent_a_retryable_failure() {
    let mut success = typed_failure();
    success["status"] = json!("ok");
    assert!(nested_failures_in(&conversation(
        "code_execution__execute_code",
        nested_result(json!([success]))
    ))
    .is_empty());
    for provenance in [
        json!({"kind":"new_kind","retryable":true}),
        json!({"kind":"timeout","retryable":"false"}),
        json!({"kind":"timeout","retryable":true,"untrusted":true}),
    ] {
        let mut record = typed_failure();
        record["failure"] = provenance;
        let outcome = tool_outcome(
            "code_execution__execute_code",
            &Ok(nested_result(json!([record]))),
        );
        assert_eq!(outcome.kind, Some(ToolErrorKind::ToolFailure));
        assert!(!outcome.retryable());
    }
}

/// `count` scripts, each written differently, that all came back with `result`.
fn different_scripts(name: &str, count: usize, result: &CallToolResult) -> Vec<Message> {
    (0..count)
        .flat_map(|index| {
            let id = format!("attempt-{index}");
            [
                request(&id, name),
                Message::user().with_tool_response(&id, Ok(result.clone())),
            ]
        })
        .collect()
}

/// What the failure guard alone says of one more script after `history`.
async fn next_script(name: &str, history: &[Message]) -> Vec<InspectionResult> {
    let next = request("next", name);
    RepetitionInspector::new(None)
        .with_failure_loop(FailureLoopConfig::default())
        .inspect(
            &[next.content[0].as_tool_request().unwrap().clone()],
            history,
            BioRouterMode::Approve,
            &biorouter::session::Session::default(),
        )
        .await
        .unwrap()
}

/// S4: a script that handled an error inside it worked. Six such scripts used
/// to block the script tool, which is also the route to the shell and the
/// editor, under a warning that said the script tool itself kept failing.
#[tokio::test]
async fn a_handled_error_warns_about_the_inner_tool_and_never_blocks_scripts() {
    let config = FailureLoopConfig::default();
    for name in ["code_execution__execute_code", "execute_code"] {
        let handled = nested_result(json!([typed_failure()]));
        for count in 1..=12 {
            let history = different_scripts(name, count, &handled);
            assert!(
                next_script(name, &history)
                    .await
                    .iter()
                    .all(|result| result.action != InspectionAction::Deny),
                "{count} scripts that worked blocked the next one"
            );
            let outcomes = tool_outcomes_since_last_progress(&history, &config);
            let nudge = failure_loop_nudge(&config, &outcomes, name);
            if count < 3 {
                assert!(nudge.is_none(), "{nudge:?}");
                continue;
            }
            let nudge = nudge.expect("a repeated inner error is still worth a warning");
            assert!(nudge.contains("'fixture__query_job_status'"), "{nudge}");
            assert!(nudge.contains("returned"), "{nudge}");
            for untrue in [
                format!("'{name}' has"),
                "blocked automatically".to_string(),
                format!("Further calls to '{name}'"),
            ] {
                assert!(!nudge.contains(&untrue), "{nudge}");
            }
        }
        let transcript = Conversation::new_unvalidated(different_scripts(name, 6, &handled));
        assert_eq!(failures_in(&transcript).1, 0);
        assert_eq!(nested_failures_in(&transcript)[0].occurrences, 6);
    }
}

/// A script that itself fails still counts against the script tool, and the
/// sixth failure of one kind in a row still stops the next.
#[tokio::test]
async fn scripts_that_fail_outright_are_still_stopped() {
    let name = "code_execution__execute_code";
    let mut failed = nested_result(json!([typed_failure()]));
    failed.is_error = Some(true);
    assert!(next_script(name, &different_scripts(name, 5, &failed))
        .await
        .is_empty());
    let history = different_scripts(name, 6, &failed);
    let stopped = next_script(name, &history).await;
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].action, InspectionAction::Deny);
    assert_eq!(
        stopped[0].finding_id.as_deref(),
        Some(FAILURE_LOOP_HARD_FINDING_ID)
    );
    let config = FailureLoopConfig::default();
    let outcomes = tool_outcomes_since_last_progress(&history, &config);
    let nudge = failure_loop_nudge(&config, &outcomes, name).unwrap();
    assert!(
        nudge.contains(&format!("'{name}' has failed 6 times")),
        "{nudge}"
    );
}

/// Handled errors before it do not count towards the stop of a script that fails.
#[tokio::test]
async fn handled_errors_are_not_counted_towards_an_outright_failure() {
    let name = "code_execution__execute_code";
    let mut history = different_scripts(name, 6, &nested_result(json!([typed_failure()])));
    let mut failed = CallToolResult::error(vec![Content::text(
        "Error: fixture__query_job_status: 404 permission denied; retry later",
    )]);
    failed.is_error = Some(true);
    history.push(request("failed", name));
    history.push(Message::user().with_tool_response("failed", Ok(failed)));
    assert!(next_script(name, &history).await.is_empty());
}

/// One script after another, each written differently, with these results.
fn scripts_with(results: &[CallToolResult]) -> Vec<Message> {
    results
        .iter()
        .enumerate()
        .flat_map(|(index, result)| {
            let id = format!("script-{index}");
            [
                request(&id, "code_execution__execute_code"),
                Message::user().with_tool_response(&id, Ok(result.clone())),
            ]
        })
        .collect()
}

fn failed_call(tool: &str, error: &str) -> Value {
    json!({
        "tool": tool, "args": "{}", "status": "error", "error": error,
        "failure": {"kind": "tool_failure", "retryable": false}
    })
}

/// A call that Biorouter refused, as the script's record states it.
fn refused_call(tool: &str, why: &str, error: &str) -> Value {
    json!({
        "tool": tool, "args": "{}", "status": "error", "error": error, "refused": why,
        "failure": {"kind": "permission_denied", "retryable": false}
    })
}

fn stopped(messages: &[Message]) -> Vec<StoppedInnerTool> {
    stopped_inner_tools(messages, &FailureLoopConfig::default())
}

/// A failure that script after script handles has a bound: at the hard stop's
/// count the tool inside is stopped, and the script tool never is.
#[test]
fn a_failure_that_scripts_keep_handling_stops_the_tool_inside_them() {
    let handled = nested_result(json!([
        {"tool": "fixture__list", "args": "{}", "status": "ok", "result_bytes": 4},
        typed_failure()
    ]));
    for count in 1..=12 {
        let now = stopped(&scripts_with(&vec![handled.clone(); count]));
        if count < 6 {
            assert!(now.is_empty(), "stopped after {count}: {now:?}");
            continue;
        }
        assert_eq!(now.len(), 1, "after {count}");
        assert_eq!(now[0].tool, "fixture__query_job_status");
        assert_eq!(now[0].streak, count as u32);
        let said = now[0].reason();
        assert!(said.contains("did not run 'fixture__query_job_status'"));
        assert!(said.contains("did NOT decline"), "{said}");
    }
}

/// Every failure a script handles counts, not only the first one it met.
#[test]
fn a_second_failing_tool_in_the_same_scripts_is_stopped_too() {
    let both = nested_result(json!([
        typed_failure(),
        failed_call("fixture__cancel_job", "no such job")
    ]));
    let tools: Vec<String> = stopped(&scripts_with(&vec![both; 6]))
        .into_iter()
        .map(|stop| stop.tool)
        .collect();
    assert_eq!(
        tools,
        ["fixture__query_job_status", "fixture__cancel_job"].map(str::to_string)
    );
}

#[test]
fn the_stop_on_an_inner_tool_holds_until_something_else_makes_progress() {
    let failing = nested_result(json!([typed_failure()]));
    let after_stop = nested_result(json!([refused_call(
        "fixture__query_job_status",
        "repeated",
        "Not run: it failed the same way too many times in a row"
    )]));
    let elsewhere = nested_result(json!([failed_call("fixture__other", "not today")]));

    // Scripts that met the stop, or that met another tool's error, keep it.
    let mut results = vec![failing.clone(); 6];
    results.extend([after_stop.clone(), elsewhere, after_stop]);
    let mut history = scripts_with(&results);
    assert_eq!(stopped(&history).len(), 1);

    let mut next_turn = history.clone();
    next_turn.push(Message::user().with_text("Try the job once more."));
    assert!(stopped(&next_turn).is_empty());

    history.push(request("clean", "code_execution__execute_code"));
    history.push(Message::user().with_tool_response(
        "clean",
        Ok(CallToolResult::success(vec![Content::text("Result: 42")])),
    ));
    assert!(stopped(&history).is_empty());
}

/// The stop is for a tool that cannot get anywhere, so each of these keeps the
/// tool: it also answered, its error keeps changing, or the guard is off.
#[test]
fn a_tool_that_gets_somewhere_inside_scripts_is_not_stopped() {
    let also_worked = nested_result(json!([
        typed_failure(),
        {"tool": "fixture__query_job_status", "args": "{}", "status": "ok", "result_bytes": 9}
    ]));
    assert!(stopped(&scripts_with(&vec![also_worked.clone(); 9])).is_empty());
    let failing = nested_result(json!([typed_failure()]));
    let mut results = vec![failing.clone(); 5];
    results.push(also_worked);
    results.extend(vec![failing.clone(); 5]);
    assert!(stopped(&scripts_with(&results)).is_empty());

    let hidden = |mark: &str| {
        let mut record = failed_call("fixture__run", "tool failed (details hidden): tool_failure");
        record["error_mark"] = json!(mark);
        nested_result(json!([record]))
    };
    let different: Vec<_> = (0..9).map(|n| hidden(&format!("mark-{n}"))).collect();
    assert!(stopped(&scripts_with(&different)).is_empty());
    assert_eq!(stopped(&scripts_with(&vec![hidden("same"); 6])).len(), 1);

    let history = scripts_with(&vec![failing; 9]);
    for config in [
        FailureLoopConfig {
            enabled: false,
            ..FailureLoopConfig::default()
        },
        FailureLoopConfig {
            hard_stop_at: Some(0),
            ..FailureLoopConfig::default()
        },
        FailureLoopConfig {
            hard_stop_at: None,
            ..FailureLoopConfig::default()
        },
    ] {
        assert!(stopped_inner_tools(&history, &config).is_empty());
    }
}

/// SG-5: a refused call never ran, so the warning says that, and does not send
/// the model looking for another way to write the call.
#[test]
fn a_caught_guard_refusal_is_told_as_a_refusal() {
    let name = "code_execution__execute_code";
    let config = FailureLoopConfig::default();
    let refusal = |path: &str| {
        nested_result(json!([refused_call(
            "developer__shell",
            "guard",
            &format!("Access to {path} is blocked by the secret guard for this folder.")
        )]))
    };
    // A refusal quotes what it refused, so its text differs from call to call.
    let results: Vec<_> = (0..6)
        .map(|n| refusal(&"abcdefgh-".repeat(n * 6 + 1)))
        .collect();
    for count in [3, 5] {
        let history = scripts_with(&results[..count]);
        let outcomes = tool_outcomes_since_last_progress(&history, &config);
        let nudge = failure_loop_nudge(&config, &outcomes, name)
            .unwrap_or_else(|| panic!("nothing said after {count} refusals"));
        assert!(
            nudge.contains("Biorouter refused 'developer__shell'"),
            "{nudge}"
        );
        assert!(nudge.contains("did not run"), "{nudge}");
        assert!(nudge.contains("another spelling"), "{nudge}");
        assert!(nudge.contains("tell the user"), "{nudge}");
        // Some reasons clear, such as a chat that is not on screen.
        assert!(
            nudge.contains("for as long as the reason it gave holds"),
            "{nudge}"
        );
        for untrue in [
            "The tool ran",
            "differently",
            "fix its cause",
            "refuse them again",
        ] {
            assert!(!nudge.contains(untrue), "{nudge}");
        }
    }
    let now = stopped(&scripts_with(&results));
    assert_eq!(now.len(), 1);
    assert!(
        now[0].reason().contains("Biorouter has refused it"),
        "{now:?}"
    );

    // The refusal is what the model must hear of, also after another error.
    let mixed = nested_result(json!([
        failed_call("fixture__other", "not today"),
        refused_call("developer__shell", "guard", "Access to it is blocked.")
    ]));
    let outcome = tool_outcome(name, &Ok(mixed));
    assert_eq!(outcome.handled.unwrap().tool, "developer__shell");
    assert_eq!(outcome.kind, Some(ToolErrorKind::PermissionDenied));
}

/// What the model is told of the only stop after these scripts, and of the
/// latest of them.
fn told(results: &[CallToolResult]) -> (StoppedInnerTool, String, String) {
    let history = scripts_with(results);
    let now = stopped(&history);
    assert_eq!(now.len(), 1, "{now:?}");
    let config = FailureLoopConfig::default();
    let nudge = failure_loop_nudge(
        &config,
        &tool_outcomes_since_last_progress(&history, &config),
        "code_execution__execute_code",
    )
    .expect("a stop is always told");
    let reason = now[0].reason();
    (now[0].clone(), reason, nudge)
}

/// The record of a script that met the stop.
fn met_the_stop(tool: &str) -> CallToolResult {
    nested_result(json!([refused_call(tool, "repeated", "Not run")]))
}

/// The user may have said no. A stop after that must not be told as a failure
/// of the tool, nor say that nobody declined, whether or not scripts have met
/// the stop itself since.
#[test]
fn a_stop_after_calls_nobody_approved_says_so() {
    let declined = nested_result(json!([refused_call(
        "developer__shell",
        "approval",
        "The user declined this call."
    )]));
    let mut results = vec![declined; 6];
    for later in 0..3 {
        let (stop, reason, nudge) = told(&results);
        assert_eq!(stop.cause, StopCause::NotApproved);
        let count = format!("approval in {} scripts in a row", 6 + later);
        assert!(reason.contains(&count), "{reason}");
        assert!(reason.contains("did not get it"), "{reason}");
        assert!(reason.contains("in another form"), "{reason}");
        assert!(stop.user_note().contains("without approval"));
        for said in [&reason, &nudge] {
            for untrue in ["failed", "NOT decline", "not decline", "refused"] {
                assert!(!said.contains(untrue), "'{untrue}' in: {said}");
            }
        }
        results.push(met_the_stop("developer__shell"));
    }
}

/// The other two causes keep their own words, also once scripts have met the
/// stop, whose own record names no cause.
#[test]
fn a_stop_names_what_led_to_it_after_scripts_have_met_it() {
    let refused = |why: Value| vec![nested_result(json!([why])); 6];
    for (mut results, cause, happened) in [
        (
            refused(failed_call("developer__shell", "no such cohort")),
            StopCause::Failed,
            "it has failed the same way in 7 scripts in a row",
        ),
        (
            refused(refused_call("developer__shell", "guard", "It is blocked.")),
            StopCause::Refused,
            "Biorouter has refused it in 7 scripts in a row",
        ),
    ] {
        results.push(met_the_stop("developer__shell"));
        let (stop, reason, _) = told(&results);
        assert_eq!(stop.cause, cause);
        assert!(reason.contains(happened), "{reason}");
        assert!(reason.contains("did NOT decline"), "{reason}");
    }
}

/// When only the stops are left on record, nothing says what came before them,
/// so no cause is given.
#[test]
fn a_stop_with_no_cause_on_record_claims_none() {
    let (stop, reason, nudge) = told(&vec![met_the_stop("developer__shell"); 2]);
    assert_eq!(stop.cause, StopCause::Unknown);
    assert!(reason.contains("2 scripts in a row"), "{reason}");
    assert!(reason.contains("was not asked about this call"), "{reason}");
    for said in [reason.as_str(), nudge.as_str(), stop.user_note()] {
        for unknown in ["failed", "decline", "refused", "approval"] {
            assert!(!said.contains(unknown), "'{unknown}' in: {said}");
        }
    }
}

/// The model may never see the stop, because its script caught that too.
#[test]
fn a_script_that_catches_the_stop_still_tells_the_model() {
    let config = FailureLoopConfig::default();
    let mut results = vec![nested_result(json!([typed_failure()])); 6];
    results.push(nested_result(json!([refused_call(
        "fixture__query_job_status",
        "repeated",
        "Not run: it failed the same way too many times in a row"
    )])));
    let outcomes = tool_outcomes_since_last_progress(&scripts_with(&results), &config);
    let nudge = failure_loop_nudge(&config, &outcomes, "code_execution__execute_code")
        .expect("told on the seventh script, between two thresholds");
    assert!(
        nudge.contains("Scripts cannot call 'fixture__query_job_status'"),
        "{nudge}"
    );
}

/// SG-5: catching a refusal does not make it anything but a refused call, so
/// it counts towards the reflect-and-replan note. An error the tool returned,
/// and a call nobody approved, still do not.
#[test]
fn caught_guard_refusals_count_towards_the_mistake_note() {
    let config = MistakeConfig::default();
    let outcome = |record: Value| {
        tool_outcome(
            "code_execution__execute_code",
            &Ok(nested_result(json!([record]))),
        )
    };
    let mut tracker = MistakeTracker::default();
    let mut refused = |tool: &str| {
        tracker.observe_tool_outcomes(
            &config,
            &[outcome(refused_call(
                tool,
                "guard",
                "Access to it is blocked.",
            ))],
        )
    };
    assert_eq!(refused("developer__shell"), None);
    assert_eq!(refused("developer__text_editor"), None);
    let note = refused("developer__shell").expect("three refused calls in a row");
    assert!(note.contains("refused your last 3 calls"), "{note}");
    assert!(note.contains("developer__text_editor"), "{note}");
    assert!(!note.contains("execute_code"), "{note}");
    assert!(!note.contains("a different input"), "{note}");

    let mut tracker = MistakeTracker::default();
    for record in [
        typed_failure(),
        refused_call("developer__shell", "approval", "The user declined it."),
    ] {
        for _ in 0..6 {
            assert_eq!(
                tracker.observe_tool_outcomes(&config, &[outcome(record.clone())]),
                None
            );
        }
    }
    assert_eq!(tracker.streak(), 0);
}
