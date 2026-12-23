//! What a turn the user STOPPED leaves in the transcript.
//!
//! A Stop trips the turn's cancellation token, and the detached runner
//! (`biorouter-server`'s `workspace::turn::drive_stream`) drops the reply stream
//! at once. The reply loop only writes an iteration's rows at the END of that
//! iteration (`persist_iteration_messages`), so everything the iteration had
//! streamed — the half-answer the user was reading when they pressed Stop — was
//! never written. And the only word that the answer had been interrupted was a
//! renderer-only "Stopped." line on a five-second timer. So a reload, a second
//! window and History all showed a chat ending on the user's message, with no
//! reply and nothing to say one had been cut off (item 7, measured 2026-09-13 on
//! `biorouter serve` and on the desktop app).
//!
//! The runner now settles a stopped turn the way it already settled the steers a
//! cancelled turn had accepted (`Agent::settle_carried_over_soft_interrupts`): it
//! hands the agent what the dropped stream can no longer write. Two things.
//!
//! 1. **The prose the reply had streamed, and only the prose.** It is what the
//!    user read, so a transcript that silently loses it disagrees with the
//!    screen it came from; and a Stop-and-Send correction ("no — the other
//!    telescope") only makes sense to the model if it can see what it is
//!    correcting. Everything else in the unfinished iteration is dropped on
//!    purpose, because a provider will refuse to replay it: a thinking block
//!    whose signature never arrived, and a tool call with no result. That is the
//!    same line `TurnAbortCode::SignedStreamTruncated` draws when it discards a
//!    partial response, and text is the part of a response that never needs a
//!    signature.
//! 2. **A durable note.** What it says depends on who ended the turn
//!    ([`TurnEnd`]).
//!
//!    - **The person cancelled it** (Stop on the desktop, a `biorouter serve`
//!      page, `biorouter session cancel`, the terminal, an ACP editor): the
//!      turn ends on the cancel note, [`TURN_STOPPED_NOTICE`], built by
//!      [`turn_stopped_note`]. It is a RECORD, not a guard (owner ruling
//!      2026-11-17): the model on its next turn and anyone reading the chat
//!      later both see that a cancel happened here, and the next message
//!      decides what follows. So it is stored as an ordinary assistant text
//!      row that both the person and the model read. It takes the place of
//!      the reply the turn did not finish, which keeps the stored chat in its
//!      user and assistant shape: the salvaged prose and the note are two
//!      assistant rows in a row, which `fix_conversation` sends as one reply,
//!      so the next request carries the note once. A system notification
//!      would not do, because every wire format drops those, and neither
//!      would a user-only notice. A tool call that was running is not in the
//!      chat, and the note does not say so, so a row before it names that
//!      call, for the model alone ([`turn_stopped_notes`]).
//!    - **Something else cancelled it** (another agent's `workspace_close`, the
//!      chat that started a subagent, a monitor, the orphan reaper, a Crew
//!      task's time limit): the turn ends on [`TURN_ENDED_NOTICE`], the short
//!      "Stopped." line every stopped turn ended on before the cancel note. It
//!      is for people only, as it always was, because the cancel note would
//!      say a person did something nobody did.
//!    - **Biorouter itself ended** while the turn ran (a crash, a kill, a
//!      signal): the turn ends on two rows ([`turn_cut_off_notes`]). The person
//!      reads [`TURN_CUT_OFF_NOTICE`]. The model reads which calls were running,
//!      in the words of `words_for_the_model`. It needs a row as it needs the
//!      cancel note: a chat left without one ends on the person's message, the
//!      next message is merged with that one (`fix_conversation`), and the model
//!      runs the old request again. A process that could not store the notes
//!      leaves them to the chat's next message, whichever surface sends it:
//!      `Agent::reply` finds the mark the turn left
//!      ([`crate::agents::open_turn`]). When they cannot be stored either, the
//!      message is refused with an error and the mark stays, so sending it again
//!      tries again.
//!    - **The turn failed**, and its error told the person: nothing is stored at
//!      the time. The model never reads that error, so the chat's next message
//!      stores a note before itself, for the model alone
//!      ([`turn_ended_early_note`]).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use rmcp::model::Role;

use crate::agents::open_turn::Unfinished;
use crate::conversation::message::{Message, MessageContent, ProvenanceKind};

/// The note a turn the person cancelled ends on: a plain record of what
/// happened, which tells the model nothing about what to do next.
///
/// ⚠ **Mirrored in the desktop** as `TURN_STOPPED_NOTICE` in
/// `ui/desktop/src/components/conversation/turnStoppedNotice.ts`, which draws a
/// stored note with this exact text as the same quiet line a confirmed Stop
/// shows live. A test below reads that file; change both or neither. A reader
/// that does not know the constant (the CLI's export, an older desktop) shows it
/// as the line of the agent's it is.
pub const TURN_STOPPED_NOTICE: &str = "The person canceled this turn before it finished.";

/// The line a turn ends on when something other than the person cancelled it,
/// and the one every stopped turn ended on before [`TURN_STOPPED_NOTICE`]: an
/// inline system notification the person sees and the model never reads.
///
/// ⚠ Mirrored in the desktop as `TURN_ENDED_NOTICE`, beside the other.
pub const TURN_ENDED_NOTICE: &str = "Stopped.";

/// What the person reads when Biorouter ended before the turn did. Stored for the person
/// alone: the model has words of its own ([`turn_cut_off_notes`]).
///
/// Both read this row in chats from before that, so it still closes a turn for the model.
///
/// ⚠ Mirrored in the desktop under the same name, beside the other two.
pub const TURN_CUT_OFF_NOTICE: &str =
    "Biorouter stopped before it finished this turn. Some of its steps may have run.";

/// How each note for the model alone begins. A model that is not told whose note it is takes
/// it for a wrong reply of its own.
const FOR_THE_MODEL: &str = "Note from Biorouter, not from the assistant: ";

/// What the model read at first about a turn that ended early. A chat can still hold it.
const EARLIER_NOTICE: &str = "This turn ended before it finished. Some of its steps may have run.";

/// How the model reads that Biorouter ended before the turn did.
const PROCESS_ENDED: [&str; 2] = ["Biorouter stopped", "before it finished this turn"];

/// How it reads that the turn ended early while the process lived on: an error, or a cancel.
const TURN_ENDED: [&str; 2] = ["this turn ended", "before it finished"];

/// What the model has to know about the calls of a turn that did not finish.
///
/// A call is stored with its result, so a call that was running is not in the chat, and a
/// model takes that as proof that it never ran. `running` names the tools of these calls, and
/// is `None` when nobody can tell ([`crate::agents::open_turn::Unfinished::calls`]).
///
/// Each part of the words is needed, so try a change of them on a real model first. "After the
/// calls listed above" keeps the call apart from a first try that a check refused, whose
/// result says "Not run". And "may have been running" did not help.
fn words_for_the_model([ended, too_early]: [&str; 2], running: Option<&[String]>) -> String {
    let what = match running {
        None => format!(
            "{too_early}. Some of its steps may have run, and a step that was running is not \
             listed above."
        ),
        Some([]) => format!(
            "{too_early}. No tool call was running then, and every call that ran is listed above."
        ),
        Some([tool]) => format!(
            "while a call of `{tool}` was running. That call came after the calls listed above \
             and is not listed, but it had started and may have had effects. The assistant must \
             not say that it did not run: it should check, or say that it cannot tell."
        ),
        // A call that has finished waits for the others of its step before it is stored.
        Some(calls) => format!(
            "while {} tool calls were running: {}. They came after the calls listed above and \
             are not listed, but they had started, some may have finished, and each may have \
             had effects. The assistant must not say that they did not run: it should check, or \
             say that it cannot tell.",
            calls.len(),
            each_once(calls)
        ),
    };
    format!("{FOR_THE_MODEL}{ended} {what}")
}

fn each_once(tools: &[String]) -> String {
    let mut names: Vec<String> = Vec::new();
    for tool in tools {
        let name = format!("`{tool}`");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

/// Who ended an unfinished turn, which decides the note it ends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// The person cancelled it: it ends on [`TURN_STOPPED_NOTICE`], which the
    /// model reads on its next turn.
    CancelledByThePerson,
    /// Something other than the person cancelled it: it ends on
    /// [`TURN_ENDED_NOTICE`], for people only.
    CancelledOtherwise,
    /// Biorouter ended, or is about to: it ends on [`TURN_CUT_OFF_NOTICE`], and
    /// on a note that the model reads on its next turn.
    CutOff,
    /// The reply stream failed. Not a cancel, so no note: the turn's error says
    /// what happened.
    Failed,
}

impl TurnEnd {
    /// The ending of a turn whose cancellation token tripped.
    pub fn cancelled(by_the_person: bool) -> Self {
        if by_the_person {
            Self::CancelledByThePerson
        } else {
            Self::CancelledOtherwise
        }
    }
}

static PROCESS_ENDS: AtomicBool = AtomicBool::new(false);

/// This process is about to leave, and stops what still runs in it. Nobody cancelled any of it,
/// so none of it may be recorded that way: a turn keeps its mark open
/// ([`crate::agents::open_turn`]) and a background tool job ends as interrupted.
pub fn process_ends() {
    PROCESS_ENDS.store(true, Ordering::SeqCst);
}

pub(crate) fn process_is_ending() -> bool {
    PROCESS_ENDS.load(Ordering::SeqCst)
}

/// The cancel note, as it is stored: an assistant text row with default
/// visibility, so the person and the model both read it.
///
/// `after_the_agents_text` says the row before it is the agent's own text (the
/// prose a stopped reply had streamed, or a note). The two rows are then sent as one reply
/// (`fix_conversation` merges consecutive assistant rows, and a later pass joins
/// their texts as written), so the note opens a new paragraph there; without
/// the break the model read "The telescope was invented inThe person
/// cancelled…". Every reader compares the note's words trimmed.
pub fn turn_stopped_note(after_the_agents_text: bool) -> Message {
    note(TURN_STOPPED_NOTICE, after_the_agents_text)
}

/// The rows a turn that the person cancelled ends on, the cancel note last. `left` is what the
/// turn's mark says.
///
/// The cancel note says nothing about a call that was running, and the model took that as
/// proof that the call never ran. So when one was, or nobody can tell, the model reads that
/// first, in a row the person does not see.
pub(crate) fn turn_stopped_notes(
    left: Option<&Unfinished>,
    after_the_agents_text: bool,
) -> Vec<Message> {
    let running = left.map(|left| left.calls.as_deref());
    match running.filter(|calls| *calls != Some(&[])) {
        Some(calls) => vec![
            turn_ended_early_note(calls, after_the_agents_text),
            turn_stopped_note(true),
        ],
        None => vec![turn_stopped_note(after_the_agents_text)],
    }
}

/// The two rows a turn ends on when Biorouter ended before it: one that only the model reads,
/// and one that only the person does. `running` is what the turn's mark says about its calls
/// ([`crate::agents::open_turn::Unfinished::calls`]).
///
/// The person's row is last, so that the chat ends on it for every surface that looks.
pub(crate) fn turn_cut_off_notes(
    running: Option<&[String]>,
    after_the_agents_text: bool,
) -> Vec<Message> {
    let words = words_for_the_model(PROCESS_ENDED, running);
    vec![
        note(&words, after_the_agents_text).agent_only(),
        note(TURN_CUT_OFF_NOTICE, after_the_agents_text).user_only(),
    ]
}

/// The note, for the model alone, of a turn whose end the person knows about.
pub(crate) fn turn_ended_early_note(
    running: Option<&[String]>,
    after_the_agents_text: bool,
) -> Message {
    let words = words_for_the_model(TURN_ENDED, running);
    note(&words, after_the_agents_text).agent_only()
}

fn note(words: &str, after_the_agents_text: bool) -> Message {
    let text = if after_the_agents_text {
        format!("\n\n{words}")
    } else {
        words.to_string()
    };
    Message::assistant().with_text(text)
}

/// The rows of the turn that `prompt` started, unless a note closes it already.
pub(crate) fn rows_to_close<'a>(rows: &'a [Message], prompt: &str) -> Option<&'a [Message]> {
    let started = rows
        .iter()
        .position(|row| row.id.as_deref() == Some(prompt))?;
    let turn = rows.get(started..)?;
    (!turn.iter().any(closes_a_turn)).then_some(turn)
}

/// Is something missing from the stored rows of a turn that did not finish: the reply, or a
/// call that was running? The words that came with that call can be stored without it, and
/// then the rows end like a reply.
pub(crate) fn lacks_its_end(turn: &[Message], running: Option<&[String]>) -> bool {
    running.is_some_and(|calls| !calls.is_empty()) || ends_before_the_reply(turn)
}

/// Do a turn's stored rows end before the agent's reply, so that the next message would
/// be read together with them?
///
/// They do when the last row the model reads is the person's message, a tool's result, or
/// a tool call with no result. Left out: rows the model gets nothing from (a notice, an
/// approval card, a form and its answer), and a note another chat left here, which asks for
/// no reply.
///
/// ⚠ This does not say that the turn was cut off. A chat the usage limit paused, one whose
/// turn still runs and a compacted one all end like this. The mark a turn leaves says it
/// ([`crate::agents::open_turn`]).
fn ends_before_the_reply(messages: &[Message]) -> bool {
    let nothing_for_the_model = |message: &Message| {
        message.content.iter().all(|content| {
            matches!(
                content,
                MessageContent::ActionRequired(_) | MessageContent::SystemNotification(_)
            )
        })
    };
    let left_by_another_chat = |message: &Message| {
        message.metadata.pinned
            && message
                .metadata
                .provenance
                .as_ref()
                .is_some_and(|from| from.kind == ProvenanceKind::AgentInjection)
    };
    messages
        .iter()
        .rev()
        .filter(|message| message.is_agent_visible())
        .find(|message| !nothing_for_the_model(message) && !left_by_another_chat(message))
        .is_some_and(|last| last.role == Role::User || last.is_tool_call())
}

/// Does the next row after `previous` (the last row the model reads) join it
/// as one reply? See [`turn_stopped_note`]. A tool call at its end does not count:
/// with no result behind it, it is left out of the request.
pub fn ends_on_the_agents_text(previous: Option<&Message>) -> bool {
    previous.is_some_and(|message| {
        let mut sent = message.content.iter().rev();
        let last = sent.find(|content| !matches!(content, MessageContent::ToolRequest(_)));
        message.role == Role::Assistant && matches!(last, Some(MessageContent::Text(_)))
    })
}

/// Is this row the cancel note? Exact words (trimmed) and shape, nothing looser.
pub fn is_turn_stopped_note(message: &Message) -> bool {
    is_note(message, TURN_STOPPED_NOTICE)
}

/// Is this row one of the notes that close a turn for the model, or the one that the person
/// reads beside it?
pub(crate) fn closes_a_turn(message: &Message) -> bool {
    [TURN_STOPPED_NOTICE, TURN_CUT_OFF_NOTICE, EARLIER_NOTICE]
        .into_iter()
        .any(|words| is_note(message, words))
        || (!message.is_user_visible()
            && words_of_the_agent(message).is_some_and(|text| text.starts_with(FOR_THE_MODEL)))
}

fn is_note(message: &Message, words: &str) -> bool {
    words_of_the_agent(message) == Some(words)
}

/// The words of a row that holds one text of the agent's and nothing else.
fn words_of_the_agent(message: &Message) -> Option<&str> {
    match message.content.as_slice() {
        [MessageContent::Text(text)] if message.role == Role::Assistant => Some(text.text.trim()),
        _ => None,
    }
}

/// The part of a stopped iteration's streamed rows that is kept.
///
/// `in_flight` is what the runner saw streamed since the iteration's last
/// `MessagesPersisted` (so, normally, nothing the store holds). `stored_ids` is
/// what the store actually holds: the runner can drop a stream in the instant
/// between a row's INSERT committing and the event naming it being yielded, and a
/// row the store already holds must never be written twice.
///
/// Kept: assistant rows the user could see, that carry an id, whose id the store
/// does not hold, reduced to their non-blank text. Rows streamed under one id are
/// folded into one, in order. Dropped: everything else — the user's own rows
/// (persisted when they were sent), inline notices (live-only narration such as
/// "Retrying (1/3)…"), thinking, tool calls and their results, and an id-less row,
/// which cannot be checked against the store and so is never guessed at.
pub fn salvage_stopped_reply(in_flight: &[Message], stored_ids: &HashSet<String>) -> Vec<Message> {
    let mut kept: Vec<Message> = Vec::new();
    for message in in_flight {
        if message.role != Role::Assistant || !message.is_user_visible() {
            continue;
        }
        let Some(id) = message.id.as_deref() else {
            continue;
        };
        if stored_ids.contains(id) {
            continue;
        }
        let text: Vec<MessageContent> = message
            .content
            .iter()
            .filter(
                |content| matches!(content, MessageContent::Text(t) if !t.text.trim().is_empty()),
            )
            .cloned()
            .collect();
        if text.is_empty() {
            continue;
        }
        match kept.iter_mut().find(|row| row.id.as_deref() == Some(id)) {
            Some(row) => append_text(row, text),
            None => {
                let mut row = message.clone();
                row.content = text;
                kept.push(row);
            }
        }
    }
    kept
}

/// Fold `text` into `row`, joining adjacent text blocks the way a streamed reply
/// is joined everywhere else (`Conversation::push`).
fn append_text(row: &mut Message, text: Vec<MessageContent>) {
    for next in text {
        match (row.content.last_mut(), next) {
            (Some(MessageContent::Text(existing)), MessageContent::Text(next)) => {
                existing.text.push_str(&next.text);
            }
            (_, next) => row.content.push(next),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::SystemNotificationType;

    fn ids(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn keeps_the_prose_of_a_reply_the_store_does_not_hold() {
        let in_flight = vec![
            Message::assistant()
                .with_id("r")
                .with_thinking("plan", "sig"),
            Message::assistant()
                .with_id("r")
                .with_text("The telescope "),
            Message::assistant().with_id("r").with_text("was invented"),
        ];
        let kept = salvage_stopped_reply(&in_flight, &ids(&[]));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id.as_deref(), Some("r"));
        assert_eq!(kept[0].as_concat_text(), "The telescope was invented");
        assert!(kept[0]
            .content
            .iter()
            .all(|c| matches!(c, MessageContent::Text(_))));
    }

    #[test]
    fn never_writes_a_row_the_store_already_holds() {
        let in_flight = vec![Message::assistant().with_id("done").with_text("persisted")];
        assert!(salvage_stopped_reply(&in_flight, &ids(&["done"])).is_empty());
    }

    #[test]
    fn drops_what_cannot_be_replayed_or_was_only_narration() {
        let in_flight = vec![
            Message::user().with_id("u").with_text("the prompt"),
            Message::assistant()
                .with_id("thinking-only")
                .with_thinking("unsigned half-thought", ""),
            Message::assistant().with_id("tool").with_tool_request(
                "call-1",
                Err(rmcp::model::ErrorData::internal_error("x", None)),
            ),
            Message::assistant()
                .with_system_notification(SystemNotificationType::InlineMessage, "Retrying (1/3)…"),
            Message::assistant().with_text("an id-less row cannot be checked"),
            Message::assistant().with_id("blank").with_text("   "),
            Message::assistant()
                .with_id("hidden")
                .with_text("model-only plumbing")
                .agent_only(),
        ];
        assert!(salvage_stopped_reply(&in_flight, &ids(&[])).is_empty());
    }

    #[test]
    fn keeps_the_text_beside_a_tool_call_but_not_the_call() {
        let in_flight = vec![Message::assistant()
            .with_id("mixed")
            .with_text("Let me check.")
            .with_tool_request(
                "call-1",
                Err(rmcp::model::ErrorData::internal_error("x", None)),
            )];
        let kept = salvage_stopped_reply(&in_flight, &ids(&[]));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].content.len(), 1);
        assert_eq!(kept[0].as_concat_text(), "Let me check.");
    }

    /// The desktop recognises a stored stop row by these texts; see the doc on
    /// [`TURN_STOPPED_NOTICE`].
    #[test]
    fn the_desktop_mirrors_the_notice_text() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ui/desktop/src/components/conversation/turnStoppedNotice.ts");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        for declaration in [
            format!("export const TURN_STOPPED_NOTICE = '{TURN_STOPPED_NOTICE}';"),
            format!("export const TURN_ENDED_NOTICE = '{TURN_ENDED_NOTICE}';"),
            format!("export const TURN_CUT_OFF_NOTICE =\n  '{TURN_CUT_OFF_NOTICE}';"),
        ] {
            assert!(
                source.contains(&declaration),
                "{} must declare `{declaration}`",
                path.display()
            );
        }
    }

    /// The cancel note is the agent's text with default visibility, the one
    /// shape every wire format carries to the model and every surface shows.
    #[test]
    fn the_cancel_note_is_text_the_person_and_the_model_read() {
        let note = turn_stopped_note(false);
        assert!(is_turn_stopped_note(&note));
        assert!(note.is_user_visible() && note.is_agent_visible());
        assert_eq!(note.as_concat_text(), TURN_STOPPED_NOTICE);
        let after_prose = turn_stopped_note(true);
        assert!(is_turn_stopped_note(&after_prose));
        assert_eq!(
            after_prose.as_concat_text(),
            format!("\n\n{TURN_STOPPED_NOTICE}"),
            "after the agent's text the note opens a new paragraph"
        );
        assert!(!note
            .content
            .iter()
            .any(|content| matches!(content, MessageContent::SystemNotification(_))));
    }

    /// Exact words and shape: a reply that says more, the person's own words,
    /// or a notice carrying the same text is not the note.
    #[test]
    fn only_the_note_itself_is_the_note() {
        let longer = Message::assistant().with_text(format!("{TURN_STOPPED_NOTICE} More."));
        let typed = Message::user().with_text(TURN_STOPPED_NOTICE);
        let notice = Message::assistant()
            .with_system_notification(SystemNotificationType::InlineMessage, TURN_STOPPED_NOTICE);
        let two = turn_stopped_note(false).with_text(" Again.");
        for lookalike in [longer, typed, notice, two] {
            assert!(!is_turn_stopped_note(&lookalike), "{lookalike:?}");
        }
    }

    #[test]
    fn the_note_opens_a_paragraph_only_after_the_agents_text() {
        let prose = Message::assistant().with_text("The telescope was invented in");
        let asked = Message::user().with_text("When?");
        let only_a_call = Message::assistant().with_tool_request(
            "call-1",
            Err(rmcp::model::ErrorData::internal_error("x", None)),
        );
        assert!(ends_on_the_agents_text(Some(&prose)));
        assert!(ends_on_the_agents_text(Some(&call())));
        assert!(!ends_on_the_agents_text(Some(&asked)));
        assert!(!ends_on_the_agents_text(Some(&only_a_call)));
        assert!(!ends_on_the_agents_text(None));
    }

    fn asked() -> Message {
        Message::user().with_text("Run the script.")
    }

    fn call() -> Message {
        Message::assistant()
            .with_text("Let me run it.")
            .with_tool_request(
                "call-1",
                Err(rmcp::model::ErrorData::internal_error("x", None)),
            )
    }

    fn result() -> Message {
        Message::user().with_tool_response(
            "call-1",
            Err(rmcp::model::ErrorData::internal_error("x", None)),
        )
    }

    #[test]
    fn rows_that_end_on_the_persons_side_end_before_the_reply() {
        for rows in [
            vec![asked()],
            vec![asked(), call()],
            vec![asked(), call(), result()],
        ] {
            assert!(ends_before_the_reply(&rows), "{rows:?}");
            // The model reads neither of these, so they do not close the turn for it.
            let mut noticed = rows.clone();
            noticed.push(
                Message::assistant()
                    .with_system_notification(SystemNotificationType::InlineMessage, "Paused."),
            );
            noticed.push(
                Message::assistant()
                    .with_text("For people only.")
                    .user_only(),
            );
            assert!(ends_before_the_reply(&noticed), "{noticed:?}");
            assert!(!noticed.iter().any(closes_a_turn), "{noticed:?}");
            // Any of the notes settles it, so none is ever stored twice. A chat from before
            // the model had words of its own holds one of the two short sentences for it.
            let ran = ["shell".to_string(), "read".to_string()];
            let notes = [
                vec![turn_stopped_note(false)],
                turn_cut_off_notes(None, true),
                turn_cut_off_notes(Some(&[]), false),
                turn_cut_off_notes(Some(&ran), true),
                vec![turn_ended_early_note(Some(&ran[..1]), false)],
                vec![note(TURN_CUT_OFF_NOTICE, true)],
                vec![note(EARLIER_NOTICE, false).agent_only()],
            ];
            for notes in notes {
                let mut settled = rows.clone();
                settled.extend(notes.clone());
                assert!(!ends_before_the_reply(&settled), "{settled:?}");
                assert!(notes.iter().all(closes_a_turn), "{notes:?}");
            }
            // The model's own reply can quote a note.
            let quoted = note(&words_for_the_model(PROCESS_ENDED, None), false);
            assert!(!closes_a_turn(&quoted));
        }
    }

    #[test]
    fn rows_that_end_on_the_agents_side_do_not_end_before_the_reply() {
        let mut left_here = Message::user()
            .with_text("The other chat finished its part.")
            .with_provenance(crate::conversation::message::MessageProvenance {
                kind: ProvenanceKind::AgentInjection,
                from_session_id: None,
                from_session_name: None,
            });
        left_here.metadata.pinned = true;
        let answered = vec![
            asked(),
            call(),
            result(),
            Message::assistant().with_text("Done."),
        ];
        let mut with_a_note = answered.clone();
        with_a_note.push(left_here);
        let hidden_from_the_model = vec![Message::user().with_text("/clear").user_only()];
        for rows in [
            vec![],
            answered,
            with_a_note,
            vec![asked(), turn_stopped_note(false)],
            hidden_from_the_model,
        ] {
            assert!(!ends_before_the_reply(&rows), "{rows:?}");
        }
    }

    /// Each of the two reads one row, so nothing is said twice to either.
    #[test]
    fn the_person_and_the_model_each_have_a_row_of_their_own() {
        for (opens, after_text) in [("", false), ("\n\n", true)] {
            let [for_the_model, for_the_person] =
                <[Message; 2]>::try_from(turn_cut_off_notes(None, after_text)).unwrap();
            assert!(!for_the_model.is_user_visible() && for_the_model.is_agent_visible());
            assert!(for_the_person.is_user_visible() && !for_the_person.is_agent_visible());
            assert_eq!(
                for_the_person.as_concat_text(),
                format!("{opens}{TURN_CUT_OFF_NOTICE}")
            );
            assert!(for_the_model
                .as_concat_text()
                .starts_with(&format!("{opens}{FOR_THE_MODEL}")));
            assert!(
                !is_turn_stopped_note(&for_the_person),
                "nobody canceled a turn that ended with its process"
            );
        }
        // The person was told when the turn ended, so this one is for the model.
        let known = turn_ended_early_note(None, false);
        assert!(!known.is_user_visible() && known.is_agent_visible());
    }

    /// The person reads the cancel note and nothing more, whatever was running.
    #[test]
    fn a_cancel_says_more_to_the_model_when_a_call_may_have_run() {
        let shell = ["shell".to_string()];
        let left = |calls: Option<&[String]>| Unfinished {
            prompt: "sent".to_string(),
            person_knows: true,
            calls: calls.map(<[String]>::to_vec),
        };
        for (left, more) in [
            (None, None),
            (Some(left(Some(&[]))), None),
            (Some(left(None)), Some(None)),
            (Some(left(Some(&shell))), Some(Some(&shell[..]))),
        ] {
            for (opens, after_text) in [("", false), ("\n\n", true)] {
                let mut notes = turn_stopped_notes(left.as_ref(), after_text);
                let last = notes.pop().unwrap();
                assert!(is_turn_stopped_note(&last), "{last:?}");
                assert!(last.is_user_visible() && last.is_agent_visible());
                let before: Vec<String> = notes.iter().map(Message::as_concat_text).collect();
                assert!(notes.iter().all(|row| !row.is_user_visible()));
                let words = more.map(|running| words_for_the_model(TURN_ENDED, running));
                let words = words.map(|words| format!("{opens}{words}"));
                assert_eq!(before, Vec::from_iter(words), "{left:?}");
                let opens = if more.is_some() { "\n\n" } else { opens };
                assert_eq!(
                    last.as_concat_text(),
                    format!("{opens}{TURN_STOPPED_NOTICE}")
                );
            }
        }
    }

    /// The call that was running is not in the chat, and the model must not take that, or a
    /// refused first try above, as proof that it did not run. Where nothing ran, or nobody
    /// knows, the words claim no more than that.
    #[test]
    fn the_model_reads_which_calls_were_running() {
        let tools = |tools: &[&str]| tools.iter().map(ToString::to_string).collect::<Vec<_>>();
        for (running, by_the_process, within_it, the_rest) in [
            (
                None,
                "Biorouter stopped before it finished this turn.",
                "this turn ended before it finished.",
                " Some of its steps may have run, and a step that was running is not listed above.",
            ),
            (
                Some(vec![]),
                "Biorouter stopped before it finished this turn.",
                "this turn ended before it finished.",
                " No tool call was running then, and every call that ran is listed above.",
            ),
            (
                Some(tools(&["developer__shell"])),
                "Biorouter stopped while a call of `developer__shell` was running.",
                "this turn ended while a call of `developer__shell` was running.",
                " That call came after the calls listed above and is not listed, but it had \
                 started and may have had effects. The assistant must not say that it did not \
                 run: it should check, or say that it cannot tell.",
            ),
            (
                Some(tools(&["shell", "read", "shell"])),
                "Biorouter stopped while 3 tool calls were running: `shell`, `read`.",
                "this turn ended while 3 tool calls were running: `shell`, `read`.",
                " They came after the calls listed above and are not listed, but they had \
                 started, some may have finished, and each may have had effects. The assistant \
                 must not say that they did not run: it should check, or say that it cannot tell.",
            ),
        ] {
            for (end, begins) in [(PROCESS_ENDED, by_the_process), (TURN_ENDED, within_it)] {
                assert_eq!(
                    words_for_the_model(end, running.as_deref()),
                    format!("Note from Biorouter, not from the assistant: {begins}{the_rest}")
                );
            }
        }
    }

    #[test]
    fn only_the_persons_cancel_ends_on_the_note() {
        assert_eq!(TurnEnd::cancelled(true), TurnEnd::CancelledByThePerson);
        assert_eq!(TurnEnd::cancelled(false), TurnEnd::CancelledOtherwise);
    }
}
