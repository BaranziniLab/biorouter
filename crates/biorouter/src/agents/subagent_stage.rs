//! One stage of delegated work: what the wait adds to the parent chat, so that
//! no answer is lost and the parent is told what is missing.

use std::collections::HashSet;
use std::sync::Arc;

use super::subagent_handle::{list_for_session, BackgroundSubagent, TerminalGeneration};
use super::subagent_result::{SubagentResult, SubagentStatus};
use crate::context_mgmt::truncate_middle_out;

/// The most one result's JSON may take, so that its 16 KiB frame never cuts it, and
/// the least it always gets.
const RESULT_MAX_BYTES: usize = 15_000;
const RESULT_MIN_BYTES: usize = 1_000;
/// The room of a stage whose chat nobody has measured.
const UNMEASURED_ROOM: usize = 100_000;
const FIELD_MAX_CHARS: usize = 1_000;
const ARTIFACTS_MAX: usize = 20;

const RETRY: &str = " Start each unfinished one again. Make it smaller if a limit stopped \
                     it. Skip it if another has done its piece.";
/// How a run can end, in the order of the count, and what to do about it. An answer may
/// say that its piece is not done, so a run that gave one is not called completed.
#[rustfmt::skip]
const ENDS: [(&str, &str); 6] = [
    ("answered", ""),
    ("incomplete", RETRY),
    ("error", RETRY),
    ("failed again", " Start what failed again once more only if it got further. Otherwise report it \
                     as not done."),
    ("blocked", " Answer a blocked one in a new call with the whole brief, or ask the user, \
                 unless you have done so."),
    ("stopped", " Leave a stopped one, unless the user asks for it."),
];

/// What one reply has told its model about the subagents of the chat.
pub(super) struct Stage {
    parent: String,
    /// The runs a count has named, or that are no news to this reply.
    counted: HashSet<String>,
    /// The titles a count has named as not finished.
    failed: HashSet<String>,
    /// The bytes the answers still to come may take together.
    room: usize,
    shortened: bool,
}

impl Stage {
    pub(super) fn new(parent: &str) -> Self {
        Self {
            parent: parent.to_string(),
            counted: HashSet::new(),
            failed: HashSet::new(),
            room: UNMEASURED_ROOM,
            shortened: false,
        }
    }

    /// At the start of a reply, with what to tell its model. What ended before it is no
    /// news. A run that was stopped since the last one stays in its own chat, and the
    /// model is told once: the chat it reads still says that the subagent works.
    pub(super) fn begin(parent: &str) -> (Self, Option<String>) {
        let mut stage = Self::new(parent);
        let mut stopped = Vec::new();
        for child in list_for_session(parent) {
            let news = |end: &TerminalGeneration| {
                end.result.cancelled && !child.latest_generation_collected()
            };
            if let Some(end) = child.terminal_generation().filter(news) {
                if child.mark_terminal_generation_collected_if_generation(end.generation) {
                    stopped.push(child.title.clone());
                }
            }
            if !child.has_unsettled_generation() {
                stage.counted.insert(run(&child));
            }
        }
        let (were, them) = match stopped.len() {
            0 => return (stage, None),
            1 => ("1 subagent was".to_string(), "it"),
            total => (format!("{total} subagents were"), "them"),
        };
        let note = format!(
            "{were} stopped before this message ({}). Start {them} again only if the user \
             wants that work to go on.",
            stopped.join(", ")
        );
        (stage, Some(note))
    }

    /// As a wait begins: the room this chat has now. One that could not be measured
    /// leaves what there was, and no answer is cut for it.
    pub(super) fn measured(&mut self, room: anyhow::Result<usize>) {
        self.room = room.unwrap_or(self.room);
    }

    fn open(&self) -> Vec<Arc<BackgroundSubagent>> {
        let mut children = list_for_session(&self.parent);
        children.retain(|child| !self.counted.contains(&run(child)));
        children
    }

    /// Whether a run ended without its answer and no count has said so.
    pub(super) fn has_gap(&self) -> bool {
        let gap = |child: &Arc<_>| how_it_ended(child).is_some_and(|end| end != "answered");
        self.open().iter().any(gap)
    }

    /// Cut `result` to its share of the room. Call it once `result` is collected.
    pub(super) fn fit(&mut self, child: &BackgroundSubagent, result: &mut SubagentResult) {
        let mut others = list_for_session(&self.parent);
        others.retain(|other| {
            other.child_session_id != child.child_session_id && other.has_unsettled_generation()
        });
        let most = (self.room / (others.len() + 1)).clamp(RESULT_MIN_BYTES, RESULT_MAX_BYTES);
        let fields = [&mut result.question, &mut result.error];
        for text in fields.into_iter().flatten() {
            *text = truncate_middle_out(text, FIELD_MAX_CHARS);
        }
        if result.artifacts.len() > ARTIFACTS_MAX {
            let more = result.artifacts.split_off(ARTIFACTS_MAX).len();
            result.artifacts.push(format!("and {more} more"));
        }
        let whole = std::mem::take(&mut result.summary);
        let length = whole.chars().count();
        let mut keep = length;
        let bytes = loop {
            result.summary = truncate_middle_out(&whole, keep);
            if keep < length {
                result.summary.push_str(&format!(
                    "\n\n[Shortened. The whole answer, or a file that holds it: \
                     workspace_read_conversation {{\"session_id\":\"{}\",\"view\":\"summary\",\
                     \"max_chars\":200000}}]",
                    child.child_session_id
                ));
            }
            let bytes = serde_json::to_string_pretty(result).map_or(0, |json| json.len());
            if bytes <= most || keep < 200 {
                break bytes;
            }
            keep = (keep * most / bytes).min(keep - keep / 10);
        };
        self.room = self.room.saturating_sub(bytes);
        self.shortened |= keep < length;
    }

    /// Count the runs no count has named, or `None` when there are none. Holds no
    /// word of a subagent: this message is trusted, and their answers are not.
    pub(super) fn note(&mut self) -> Option<String> {
        let open = self.open();
        let (mut ended, mut working) = (Vec::new(), 0);
        for child in &open {
            // Before its end is read: a turn that starts in between is for the next count.
            let this = run(child);
            let Some(end) = how_it_ended(child) else {
                working += 1;
                continue;
            };
            let again = matches!(end, "incomplete" | "error") && self.failed.contains(&child.title);
            ended.push((if again { "failed again" } else { end }, child));
            self.counted.insert(this);
        }
        let (mut parts, mut advice) = (Vec::new(), String::new());
        for (end, what_to_do) in ENDS {
            let named = ended.iter().filter(|(known, _)| *known == end);
            let titles: Vec<&str> = named.map(|(_, child)| child.title.as_str()).collect();
            if titles.is_empty() {
                continue;
            }
            parts.push(format!("{} {end} ({})", titles.len(), titles.join(", ")));
            if end == "answered" {
                // A later piece with this name, such as its check, gets its own second try.
                self.failed
                    .retain(|title| !titles.contains(&title.as_str()));
            }
            if what_to_do == RETRY {
                self.failed
                    .extend(titles.iter().map(|title| title.to_string()));
            }
            if !advice.contains(what_to_do) {
                advice.push_str(what_to_do);
            }
        }
        if std::mem::take(&mut self.shortened) {
            advice.push_str(
                " An answer marked Shortened is whole in its own chat: make the call in it only \
                 if you need the part that was cut.",
            );
        }
        if working > 0 {
            parts.push(format!("{working} still running"));
            advice.push_str(" The rest are added when you end your reply.");
        } else {
            // A model once wrote that it had started the checks, started none, and the turn ended.
            advice.push_str(
                " Go on with the user's task: a piece an answer left undone, the next stage, or \
                 your final answer. No subagent is running now, so a reply that starts none ends \
                 your work.",
            );
        }
        let (total, parts) = (open.len(), parts.join(", "));
        let plural = if total == 1 { "" } else { "s" };
        (total > 0).then(|| format!("{total} subagent{plural}: {parts}.{advice}"))
    }
}

/// One run of one subagent.
fn run(child: &Arc<BackgroundSubagent>) -> String {
    format!(
        "{}/{}",
        child.child_session_id,
        child.child_turn_generation()
    )
}

/// `None` while it works or its answer is still to come.
fn how_it_ended(child: &Arc<BackgroundSubagent>) -> Option<&'static str> {
    let settled = |_: &TerminalGeneration| !child.has_unsettled_generation();
    let result = child.terminal_generation().filter(settled)?.result;
    Some(match result.status {
        SubagentStatus::Completed => "answered",
        _ if result.cancelled || result.stopped_by_monitor.is_some() => "stopped",
        status => status.as_str(),
    })
}

#[cfg(test)]
#[path = "subagent_stage_tests.rs"]
mod tests;
