//! What one stage adds to the parent chat: every answer within its room, and a
//! count that names each subagent once.

use super::*;
use crate::agents::subagent_handle::{begin_child_turn, record_child_turn_terminal};
use tokio_util::sync::CancellationToken;

const GO_ON: &str =
    " Go on with the user's task: a piece an answer left undone, the next stage, or \
                     your final answer. No subagent is running now, so a reply that starts none \
                     ends your work.";

fn a_parent() -> String {
    format!("stage-parent-{}", uuid::Uuid::new_v4())
}

fn start(parent: &str, title: &str) -> Arc<BackgroundSubagent> {
    let child = format!("stage-child-{}", uuid::Uuid::new_v4());
    BackgroundSubagent::register(parent, child, title, CancellationToken::new())
}

fn ended(status: SubagentStatus, summary: &str) -> SubagentResult {
    let mut result = SubagentResult::from_error("the reason");
    result.error = (status == SubagentStatus::Error).then(|| "the reason".to_string());
    result.status = status;
    result.summary = summary.to_string();
    result
}

fn done(summary: &str) -> SubagentResult {
    ended(SubagentStatus::Completed, summary)
}

/// The result of a run someone stopped.
fn stopped_run() -> SubagentResult {
    let mut result = ended(SubagentStatus::Incomplete, "Half of it.");
    result.mark_cancelled();
    result
}

/// What the wait does with an answer that is ready. The JSON it adds.
fn add(stage: &mut Stage, child: &BackgroundSubagent) -> String {
    let end = child.terminal_generation().expect("the run has ended");
    assert!(child.mark_terminal_generation_collected_if_generation(end.generation));
    let mut result = end.result;
    stage.fit(child, &mut result);
    serde_json::to_string_pretty(&result).unwrap()
}

fn read(json: &str) -> serde_json::Value {
    serde_json::from_str(json).expect("what is added is whole JSON")
}

#[test]
fn every_answer_fits_its_frame_whatever_it_is_made_of() {
    let long = [
        "\"quoted\" \\ and\nbroken ".repeat(1_850),
        "图书馆的每一份报告都要读完。".repeat(2_900),
        "A plain sentence of the answer. ".repeat(1_300),
    ];
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    for summary in &long {
        let length = summary.chars().count();
        assert!(length >= 39_000);
        let child = start(&parent, "long");
        child.complete(done(summary));
        let json = add(&mut stage, &child);
        assert!(json.len() <= RESULT_MAX_BYTES, "{} bytes", json.len());
        assert!(json.len() > RESULT_MAX_BYTES / 2, "{} bytes", json.len());
        let text = read(&json)["summary"].as_str().unwrap().to_string();
        let start: String = summary.chars().take(15).collect();
        let end: String = summary.chars().skip(length - 15).collect();
        assert!(text.starts_with(&start) && text.contains(&end));
        let call = text
            .split_once("workspace_read_conversation ")
            .and_then(|(_, call)| call.strip_suffix(']'))
            .expect("it ends with the call that gives it whole");
        assert_eq!(
            read(call),
            serde_json::json!({
                "session_id": child.child_session_id,
                "view": "summary",
                "max_chars": 200_000,
            })
        );
    }
}

#[test]
fn a_short_answer_is_added_as_it_is() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    let child = start(&parent, "short");
    let mut result = done("Four chairs.");
    result.artifacts = vec!["chairs.csv".into()];
    child.complete(result.clone());
    assert_eq!(
        add(&mut stage, &child),
        serde_json::to_string_pretty(&result).unwrap()
    );
    assert_eq!(
        stage.note().unwrap(),
        format!("1 subagent: 1 answered (short).{GO_ON}")
    );
}

#[test]
fn many_files_and_a_long_error_are_cut_too() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    let child = start(&parent, "files");
    let mut result = ended(SubagentStatus::Error, "Half of it is done.");
    result.error = Some("the reason ".repeat(8_200));
    result.question = Some("which one? ".repeat(8_200));
    result.artifacts = (0..900).map(|n| format!("out/table-{n}.csv")).collect();
    child.complete(result);
    let json = add(&mut stage, &child);
    assert!(json.len() <= RESULT_MAX_BYTES, "{} bytes", json.len());
    let read = read(&json);
    assert_eq!(read["summary"], "Half of it is done.");
    assert_eq!(read["artifacts"].as_array().unwrap().len(), 21);
    assert_eq!(read["artifacts"][20], "and 880 more");
}

/// However many there are, they share the room: none takes what the rest need,
/// and what a short one leaves goes to the others.
#[test]
fn the_answers_of_a_stage_share_its_room() {
    // The last one could not be measured. No answer is cut to its first words for that.
    for (count, measured) in [
        (1, Some(9_000)),
        (12, Some(64_000)),
        (64, Some(64_000)),
        (12, None),
    ] {
        let parent = a_parent();
        let mut stage = Stage::new(&parent);
        let room = measured.unwrap_or(100_000);
        stage.measured(measured.ok_or_else(|| anyhow::anyhow!("no session")));
        let children: Vec<_> = (0..count)
            .map(|n| start(&parent, &format!("part {n:02}")))
            .collect();
        for child in &children {
            child.complete(done(&"One more sentence of the answer. ".repeat(600)));
        }
        let sizes: Vec<usize> = children
            .iter()
            .map(|child| add(&mut stage, child))
            .inspect(|json| assert!(read(json)["summary"].is_string()))
            .map(|json| json.len())
            .collect();
        let total: usize = sizes.iter().sum();
        assert!(total <= room, "{count}: {total} bytes of {room}");
        assert!(total > room / 2, "{count}: {total} bytes of {room}");
        let most = room / count;
        assert!(sizes.iter().all(|size| *size > most / 2), "{sizes:?}");
    }

    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    stage.room = 12_000;
    let (short, long) = (start(&parent, "short"), start(&parent, "long"));
    short.complete(done("Nothing."));
    long.complete(done(&"One more sentence of the answer. ".repeat(600)));
    add(&mut stage, &short);
    assert!(add(&mut stage, &long).len() > 9_000);
}

/// With no room left an answer is still added: its start, and the call.
#[test]
fn a_full_window_still_gets_the_start_of_an_answer_and_the_call() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    stage.room = 0;
    let child = start(&parent, "late");
    child.complete(done(&format!("It is four. {}", "More words. ".repeat(900))));
    let json = add(&mut stage, &child);
    assert!(json.len() <= RESULT_MIN_BYTES + 200, "{} bytes", json.len());
    let text = read(&json)["summary"].as_str().unwrap().to_string();
    assert!(text.starts_with("It is four."), "{text}");
    assert!(text.contains("workspace_read_conversation {"), "{text}");
}

#[test]
fn the_count_names_every_subagent_once_and_says_what_to_do() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    assert_eq!(stage.note(), None, "nothing to say of no subagents");

    let secret = "words of a subagent";
    let children: Vec<_> = (1..=12)
        .map(|n| start(&parent, &format!("paper {n:02}")))
        .collect();
    for (n, child) in (1..).zip(&children) {
        let status = match n {
            7 => SubagentStatus::Incomplete,
            11 => SubagentStatus::Error,
            _ => SubagentStatus::Completed,
        };
        child.complete(ended(status, secret));
        add(&mut stage, child);
    }
    let answered: Vec<String> = (1..=12)
        .filter(|n| ![7, 11].contains(n))
        .map(|n| format!("paper {n:02}"))
        .collect();
    let count = stage.note().unwrap();
    assert_eq!(
        count,
        format!(
            "12 subagents: 10 answered ({}), 1 incomplete (paper 07), 1 error (paper 11). \
             Start each unfinished one again. Make it smaller if a limit stopped it. \
             Skip it if another has done its piece.{GO_ON}",
            answered.join(", ")
        )
    );
    assert!(!count.contains(secret) && !count.contains("the reason"));
    assert_eq!(stage.note(), None, "each run is counted once");

    // The two are started again; one fails a second time.
    for (title, status) in [
        ("paper 07", SubagentStatus::Completed),
        ("paper 11", SubagentStatus::Error),
    ] {
        let child = start(&parent, title);
        child.complete(ended(status, secret));
        add(&mut stage, &child);
    }
    assert_eq!(
        stage.note().unwrap(),
        format!(
            "2 subagents: 1 answered (paper 07), 1 failed again (paper 11). Start what \
             failed again once more only if it got further. Otherwise report it as not done.{GO_ON}"
        )
    );

    // Paper 07 is done, so a check that carries its name gets its own second try.
    let check = start(&parent, "paper 07");
    check.complete(ended(SubagentStatus::Error, secret));
    add(&mut stage, &check);
    let count = stage.note().unwrap();
    assert!(
        count.starts_with("1 subagent: 1 error (paper 07). Start each unfinished one again"),
        "{count}"
    );
}

#[test]
fn the_count_says_what_is_blocked_stopped_or_still_running() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    let [asks, stopped, _works] = ["asks", "stopped", "works"].map(|title| start(&parent, title));
    asks.complete(ended(SubagentStatus::Blocked, "Which of the two?"));
    stopped.complete(stopped_run());
    add(&mut stage, &asks);
    add(&mut stage, &stopped);
    assert_eq!(
        stage.note().unwrap(),
        "3 subagents: 1 blocked (asks), 1 stopped (stopped), 1 still running. Answer a \
         blocked one in a new call with the whole brief, or ask the user, unless you have \
         done so. Leave a stopped one, unless the user asks for it. The rest are added when \
         you end your reply."
    );
}

#[test]
fn a_shortened_answer_is_said_to_be_one() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    for (title, said) in [("long", true), ("short", false)] {
        let child = start(&parent, title);
        let times = if said { 2_000 } else { 1 };
        child.complete(done(&"One more sentence. ".repeat(times)));
        add(&mut stage, &child);
        let shortened = " An answer marked Shortened is whole in its own chat: make the call \
                         in it only if you need the part that was cut.";
        let shortened = if said { shortened } else { "" };
        assert_eq!(
            stage.note().unwrap(),
            format!("1 subagent: 1 answered ({title}).{shortened}{GO_ON}")
        );
    }
}

/// A watch may take a failure out of the wait's hands. The count still names it,
/// once; a completed answer a watch took is no gap.
#[test]
fn a_gap_a_watch_collected_is_named_once() {
    let parent = a_parent();
    let mut stage = Stage::new(&parent);
    for (title, status, gap) in [
        ("fine", SubagentStatus::Completed, false),
        ("broken", SubagentStatus::Error, true),
    ] {
        let child = start(&parent, title);
        child.complete(ended(status, "said to the watch"));
        assert!(!stage.has_gap(), "its answer is still to come");
        assert!(child.mark_collected_if_generation(child.child_turn_generation()));
        assert_eq!(stage.has_gap(), gap, "{title}");
    }
    let count = stage.note().unwrap();
    assert!(
        count.starts_with("2 subagents: 1 answered (fine), 1 error (broken)."),
        "{count}"
    );
    assert!(!stage.has_gap());
    assert_eq!(stage.note(), None);
}

/// A reply counts what it waited for. What ended and was read before it is no
/// news, a run the person stopped stays in its own chat and is named once, and an
/// answer nobody has read yet is still added.
#[test]
fn a_reply_leaves_out_what_was_read_or_stopped_before_it() {
    let parent = a_parent();
    let [read, stopped, finished, waiting] =
        ["read", "stopped", "finished", "waiting"].map(|title| start(&parent, title));
    read.complete(ended(SubagentStatus::Error, "read"));
    assert!(read.mark_collected_if_generation(read.child_turn_generation()));
    stopped.complete(stopped_run());
    // The Stop came when this one had already finished its work.
    finished.complete(done("finished"));
    finished.cancel();
    waiting.complete(done("waiting"));

    let (mut stage, told) = Stage::begin(&parent);
    assert_eq!(
        told.as_deref(),
        Some(
            "1 subagent was stopped before this message (stopped). Start it again only if the \
             user wants that work to go on."
        )
    );
    assert_eq!(Stage::begin(&parent).1, None, "it is told once");
    assert!(stopped.latest_generation_collected(), "it is not added");
    assert!(!finished.latest_generation_collected());
    assert!(!waiting.latest_generation_collected());
    assert!(!stage.has_gap());
    add(&mut stage, &finished);
    add(&mut stage, &waiting);
    assert_eq!(
        stage.note().unwrap(),
        format!("2 subagents: 2 answered (finished, waiting).{GO_ON}")
    );

    // A later turn of a counted subagent is a new run.
    begin_child_turn(&read.child_session_id);
    assert!(stage
        .note()
        .unwrap()
        .starts_with("1 subagent: 1 still running."));
}

/// Stop ends one run. A later run of the same subagent has its own ending, which
/// is added and named like any other.
#[test]
fn a_stop_belongs_to_the_run_it_stopped() {
    let parent = a_parent();
    let child = start(&parent, "asked twice");
    child.cancel();
    child.complete(stopped_run());
    assert!(!Stage::begin(&parent).0.has_gap());

    begin_child_turn(&child.child_session_id);
    let asks = ended(SubagentStatus::Blocked, "Which of the two?");
    record_child_turn_terminal(&child.child_session_id, asks);
    let (mut stage, told) = Stage::begin(&parent);
    assert_eq!(told, None);
    assert!(!child.latest_generation_collected(), "its question is news");
    add(&mut stage, &child);
    let count = stage.note().unwrap();
    assert!(
        count.starts_with("1 subagent: 1 blocked (asked twice). Answer a blocked one"),
        "{count}"
    );
}
