//! The planning gate: native control of a multi-step turn's checklist.
//!
//! The Todo capability could always keep a checklist; nothing made the model
//! keep one. The only trigger was an advisory paragraph in `system.md`,
//! `TodoClient::get_moim` renders nothing while the list is empty, and the
//! hard-coded "don't stop with unchecked todos" gate was removed for
//! re-injecting a fake user message forever (the NOTE near the top of
//! `agent.rs`). Measured on 2026-09-10: three multi-step QA sessions, zero
//! checklists. This module is the harness half of the fix — three behaviours,
//! each bounded, each of which a model that disagrees can get past:
//!
//! 1. **Reminder.** A turn whose prompt [`classify_request`] reads as several
//!    steps, in a session whose checklist is empty, carries a "write the
//!    checklist first" line in its MOIM block until the list exists.
//! 2. **Redirect.** The first batch of non-Todo tool calls in such a turn is
//!    refused with a pointer back to `todo__todo_write` — ONCE per turn. A model
//!    that states a reason and repeats the call gets it run.
//! 3. **Stop check.** A turn that created or changed the checklist cannot end
//!    while items are not started or in progress, unless its final message
//!    names each one. An item marked blocked never holds the turn. It
//!    blocks at most [`STOP_HOOK_BLOCK_CAP`] times per turn and, unlike the
//!    Stop-hook counter, the count does NOT reset when tools run — so a model
//!    that keeps stopping cannot cycle until `max_turns`. It is skipped when a
//!    person ended the work: they declined a call in the turn's last step, or
//!    pressed Stop. When other work followed a decline, the open items must still
//!    be named, and the message asks for that instead of for the work. So it does
//!    in a later turn about the items that a stopped turn left open: the person
//!    stopped that work, and only they can ask for it again.
//!
//! **Scope** is one predicate, [`enforcement_applies`], read by both the turn
//! and the system prompt so the prompt can never promise what the turn does not
//! do: tool-running modes only (not Chat), not a subagent, not a coding-agent
//! provider (its tool calls run through the bridge, which never passes the
//! reply loop's gate), and only while `todo__todo_write` is on the model's
//! roster. Disable the Todo capability and none of it fires.
//!
//! Everything that runs inside the reply loop lives here, as `Agent` methods,
//! so the `reply_internal` generator only calls them — its `poll` frame sits a
//! few percent under the thread stack in debug builds, and every line kept out
//! of it is paid for two or three times over during delegation.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::PoisonError;

use once_cell::sync::Lazy;
use regex::Regex;
use rmcp::model::{Role, Tool};

use crate::agents::final_output_tool::FINAL_OUTPUT_TOOL_NAME;
use crate::agents::stopped_turn::closes_a_turn;
use crate::agents::todo_extension::{is_todo_tool_name, TODO_WRITE_TOOL_NAME};
use crate::agents::tool_execution::says_a_person_declined;
use crate::config::BioRouterMode;
use crate::conversation::message::{Message, MessageContent, ToolRequest, ToolResponse};
use crate::conversation::Conversation;
use crate::hooks::STOP_HOOK_BLOCK_CAP;
use crate::session::extension_data::{TodoItem, TodoState, TodoStatus};
use crate::session::session_manager::SessionType;
use crate::session::Session;
use crate::tool_inspection::{InspectionAction, InspectionResult};

use super::Agent;

/// `InspectionResult::inspector_name` on the gate's refusals, so the denial
/// path hands the model the real reason instead of claiming the user declined.
pub(crate) const PLANNING_GATE_NAME: &str = "planning_gate";

/// The two Todo calls that put items on an empty checklist. A batch carrying
/// one is writing the plan in the same step as the work, so the gate lets the
/// whole batch through.
const CHECKLIST_SEEDING_TOOLS: [&str; 2] = ["todo__todo_write", "todo__todo_add"];

/// Sessions whose turn state one [`Agent`] keeps at once. An entry outlives its
/// turn only until the session's next turn replaces it; the bound is for a
/// daemon hosting many chats on one agent (`biorouter web`).
const MAX_TRACKED_SESSIONS: usize = 256;

// ---------------------------------------------------------------------------
// The classifier
// ---------------------------------------------------------------------------

/// Why a request reads as several steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiStep {
    /// A numbered (`1.`, `2)`, `(3)`, `Step 4:`) or bulleted list of actions.
    List { items: usize },
    /// Three or more instructions in a row, each opening with an action verb.
    Instructions { count: usize },
    /// Two or more instructions joined by an explicit sequencing word — "then",
    /// "after that", "finally", "steps".
    Sequenced { count: usize },
}

impl MultiStep {
    fn describe(self) -> String {
        match self {
            Self::List { items } => format!("a list of {items} steps"),
            Self::Instructions { count } => format!("{count} separate instructions"),
            Self::Sequenced { count } => format!("{count} instructions in sequence"),
        }
    }
}

/// Code is pasted data, never the request's own steps: a stack trace with
/// numbered frames is not a plan.
static FENCED_CODE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)```.*?(?:```|\z)").expect("valid regex"));

/// Inline code, replaced by a neutral word so `write `x.txt`` keeps its verb.
static INLINE_CODE: Lazy<Regex> = Lazy::new(|| Regex::new(r"`[^`\n]+`").expect("valid regex"));

/// A numbered-list marker: `1.` `2)` `(3)` or `Step 4:`, after the start of the
/// text, whitespace or a bracket, and before whitespace. The whitespace on both
/// sides is what keeps `3.12` and `v1.2` out.
static NUMBERED_MARKER: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[\s(\[])(?:step\s+)?\(?(\d{1,2})[.):]\s+").expect("valid regex")
});

/// A bulleted line.
static BULLET: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?m)^[ \t]*[-*+•][ \t]+(\S[^\n]*)$").expect("valid regex"));

/// Where one instruction ends and the next may begin. `.` counts only before
/// whitespace, so `hello.txt` and `3.12` stay whole.
static CLAUSE_BREAK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)[.!?;:](?:\s+|$)|[,\n]|\b(?:and|then|after\s+that|afterwards?|finally|lastly|also|plus)\b",
    )
    .expect("valid regex")
});

/// An explicit statement that the work comes in order.
static SEQUENCE_CUE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:then|after\s+that|afterwards?|finally|lastly|followed\s+by|once\s+(?:that|this|it)(?:'s|\s+is)?\s+(?:done|finished|complete)|steps?)\b",
    )
    .expect("valid regex")
});

/// A request for an explanation, not for work. "How do I create a venv and
/// then install the deps?" names two actions in sequence and wants neither
/// performed; the system prompt already says to answer those first.
static INFORMATIONAL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:how\s+(?:to|do|does|did|can|could|would|should|might|is|are)|what(?:'s|\s+is)\s+the\s+(?:best\s+)?way\s+to|explain\s+how|walk\s+me\s+through)\b",
    )
    .expect("valid regex")
});

/// Verbs that open an instruction to DO something — to files, data, code, a
/// service. Base forms only: an imperative uses them, a description ("it
/// validates each row") does not. Answer-shaped verbs (explain, describe,
/// summarize, tell, compare, show, translate) are left out on purpose: three
/// questions in a row are not three steps of work.
const ACTION_VERB_LIST: &str = "\
    add adjust aggregate align analyze analyse annotate append apply archive assemble \
    attach audit automate backup benchmark bisect build bump calculate cancel capture cd \
    change check checkout chmod clean clear clone close cluster collect combine commit \
    compile compress compute concatenate configure connect convert copy correct count \
    crawl create crop curl debug decompress decrypt deduplicate delete deploy detect \
    diff disable download draw drop dump duplicate edit email embed enable encode \
    encrypt erase estimate evaluate execute expand export extend extract fetch filter \
    find fit fix flatten fork format gather generate get grep group gunzip gzip hash \
    identify implement import increase index ingest initialize initialise insert inspect \
    install integrate join kill label launch lint link list load locate lookup make map \
    mark measure merge migrate mkdir modify monitor mount move mv normalize normalise \
    notify open optimize optimise organize organise package parse paste patch ping plot \
    populate post prepare preprocess print process profile prune publish pull push put \
    query rank read rebase rebuild record recompute redact redo reduce refactor refresh \
    regenerate register reindex reinstall release reload remove rename render reorder \
    reorganize repair replace replicate reproduce request rerun resample reset reshape \
    resize resolve restart restore restructure retrain retrieve retry revert review \
    rewrite rm rotate run sample save scaffold scale scan schedule scrape search seed \
    select send separate serialize set setup share shuffle sign simulate slice smooth \
    sort split stage standardize start stash stop store strip submit subset subtract sum \
    swap switch symlink sync tabulate tag tar test tidy tokenize touch trace track train \
    transfer transform transpose trigger trim truncate tune uncompress undo uninstall \
    unpack unzip update upgrade upload validate verify visualize visualise watch wget \
    wire wrap write zip";

static ACTION_VERBS: Lazy<HashSet<&'static str>> =
    Lazy::new(|| ACTION_VERB_LIST.split_whitespace().collect());

/// Words that can precede an instruction's verb without changing it. Longest
/// first, so "i need you to" is stripped before "i need to" is tried.
const FILLERS: &[&[&str]] = &[
    &["i", "would", "like", "you", "to"],
    &["i'd", "like", "you", "to"],
    &["i", "want", "you", "to"],
    &["i", "need", "you", "to"],
    &["go", "ahead", "and"],
    &["make", "sure", "to"],
    &["make", "sure", "you"],
    &["i", "need", "to"],
    &["i", "want", "to"],
    &["we", "need", "to"],
    &["you", "need", "to"],
    &["after", "that"],
    &["can", "you"],
    &["could", "you"],
    &["would", "you"],
    &["will", "you"],
    &["you", "should"],
    &["let", "us"],
    &["try", "to"],
    &["please"],
    &["kindly"],
    &["then"],
    &["and"],
    &["also"],
    &["now"],
    &["just"],
    &["next"],
    &["finally"],
    &["lastly"],
    &["first"],
    &["firstly"],
    &["second"],
    &["secondly"],
    &["third"],
    &["thirdly"],
    &["afterwards"],
    &["afterward"],
    &["let's"],
    &["lets"],
    &["step"],
    &["so"],
];

/// Read the user's prompt and say whether it asks for several steps of work.
///
/// Deliberately a small, conservative heuristic — English cues only, and a
/// false negative is cheap (the system prompt still asks the model to plan)
/// where a false positive costs one redirected tool call. It fires on:
///
/// * a numbered or bulleted list whose items open with action verbs — or of
///   three or more items introduced by an instruction ("Build a page with:
///   1. a header 2. a footer 3. a nav bar");
/// * three or more instructions, each opening with an action verb;
/// * two or more instructions joined by a sequencing word ("then", "after
///   that", "finally", "steps").
///
/// A request for an explanation ("how do I …") never fires, and fenced or
/// inline code is ignored.
pub fn classify_request(text: &str) -> Option<MultiStep> {
    let prose = prose_only(text);
    if INFORMATIONAL.is_match(&prose) {
        return None;
    }
    if let Some(items) = listed_steps(&prose) {
        return Some(MultiStep::List { items });
    }
    let count = action_clause_count(&prose);
    if count >= 3 {
        Some(MultiStep::Instructions { count })
    } else if count >= 2 && SEQUENCE_CUE.is_match(&prose) {
        Some(MultiStep::Sequenced { count })
    } else {
        None
    }
}

fn prose_only(text: &str) -> String {
    let without_fences = FENCED_CODE.replace_all(text, "\n");
    INLINE_CODE.replace_all(&without_fences, "x").into_owned()
}

/// The longest list in `prose` that reads as steps, as its item count.
fn listed_steps(prose: &str) -> Option<usize> {
    [numbered_list(prose), bulleted_list(prose)]
        .into_iter()
        .flatten()
        .filter(|(intro, items)| list_is_steps(intro, items))
        .map(|(_, items)| items.len())
        .max()
}

fn list_is_steps(intro: &str, items: &[&str]) -> bool {
    if items.len() < 2 {
        return false;
    }
    let actions = items.iter().filter(|item| starts_with_action(item)).count();
    actions >= 2 || (items.len() >= 3 && intro_is_instruction(intro))
}

/// Does the line that introduces a list tell the model to do something?
fn intro_is_instruction(intro: &str) -> bool {
    let line = intro.trim_end().rsplit('\n').next().unwrap_or_default();
    action_clause_count(line) >= 1
}

/// The longest `1, 2, 3, …` run of numbered markers, as the text before it and
/// the items it numbers.
fn numbered_list(prose: &str) -> Option<(&str, Vec<&str>)> {
    // (marker start, item start) for each marker in the run being built.
    let mut best: Vec<(usize, usize)> = Vec::new();
    let mut run: Vec<(usize, usize)> = Vec::new();
    for captures in NUMBERED_MARKER.captures_iter(prose) {
        let (Some(whole), Some(number)) = (captures.get(0), captures.get(1)) else {
            continue;
        };
        let Ok(number) = number.as_str().parse::<usize>() else {
            continue;
        };
        if number == run.len() + 1 {
            run.push((whole.start(), whole.end()));
        } else if number == 1 {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            } else {
                run.clear();
            }
            run.push((whole.start(), whole.end()));
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    let &(list_start, _) = best.first().filter(|_| best.len() >= 2)?;
    // Every offset here is a regex match boundary or a `find` result, so a
    // char boundary; `get` only states that without an index that could panic.
    let items = best
        .iter()
        .enumerate()
        .map(|(index, &(_, item_start))| {
            let end = match best.get(index + 1) {
                Some(&(next_marker, _)) => next_marker,
                // The last item ends with its line: an inline list has one line,
                // and prose after a line list is not part of its last step.
                None => prose
                    .get(item_start..)
                    .and_then(|rest| rest.find('\n'))
                    .map_or(prose.len(), |offset| item_start + offset),
            };
            prose.get(item_start..end).unwrap_or_default().trim()
        })
        .collect();
    Some((prose.get(..list_start).unwrap_or_default(), items))
}

fn bulleted_list(prose: &str) -> Option<(&str, Vec<&str>)> {
    let mut first_start = None;
    let mut items = Vec::new();
    for captures in BULLET.captures_iter(prose) {
        let (Some(whole), Some(item)) = (captures.get(0), captures.get(1)) else {
            continue;
        };
        first_start.get_or_insert(whole.start());
        items.push(item.as_str().trim());
    }
    let start = first_start?;
    (items.len() >= 2).then(|| (prose.get(..start).unwrap_or_default(), items))
}

fn action_clause_count(prose: &str) -> usize {
    CLAUSE_BREAK
        .split(prose)
        .filter(|clause| starts_with_action(clause))
        .count()
}

fn starts_with_action(clause: &str) -> bool {
    let words = words(clause);
    strip_fillers(&words)
        .first()
        .is_some_and(|word| ACTION_VERBS.contains(word.as_str()))
}

/// Lower-cased words, keeping an inner apostrophe ("let's", "i'd").
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
        .map(|word| {
            word.trim_matches(|c| c == '\'' || c == '’')
                .replace('’', "'")
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn strip_fillers(mut words: &[String]) -> &[String] {
    loop {
        // A list number or a stray count ("2 files") is not the verb.
        if words
            .first()
            .is_some_and(|word| word.chars().all(|c| c.is_ascii_digit()))
        {
            words = &words[1..];
            continue;
        }
        let Some(filler) = FILLERS.iter().find(|filler| {
            words.len() >= filler.len() && filler.iter().zip(words).all(|(a, b)| *a == b)
        }) else {
            return words;
        };
        words = &words[filler.len()..];
    }
}

// ---------------------------------------------------------------------------
// Scope
// ---------------------------------------------------------------------------

/// Does the gate run for this conversation? The ONE answer, read by the turn
/// (`Agent::begin_planning_turn`) and by the system prompt
/// (`prepare_tools_and_prompt_for_provider`), so the prompt describes exactly
/// what the turn enforces.
///
/// * Chat mode runs no tools, so there is no tool call to redirect.
/// * A subagent's turn ends with an observe-only `SubagentStop`, never a
///   blockable Stop, so the stop check could not run there anyway; its task
///   was written by a parent model that keeps its own checklist.
/// * A coding-agent provider's tool calls run through the tool bridge, which
///   inspects them on its own path and never reaches the reply loop's gate.
/// * No `todo__todo_write` on the roster means nothing the gate could point at.
pub(crate) fn enforcement_applies<'a>(
    mode: BioRouterMode,
    is_subagent: bool,
    bridge_surface: bool,
    tool_names: impl IntoIterator<Item = &'a str>,
) -> bool {
    mode != BioRouterMode::Chat
        && !is_subagent
        && !bridge_surface
        && tool_names
            .into_iter()
            .any(|name| name == TODO_WRITE_TOOL_NAME)
}

// ---------------------------------------------------------------------------
// Turn state
// ---------------------------------------------------------------------------

/// One turn's gate state.
#[derive(Debug, Clone)]
struct TurnPlan {
    /// Why this turn's prompt reads as several steps, when it does.
    signal: Option<MultiStep>,
    /// The checklist had no items when the turn opened.
    list_was_empty: bool,
    /// [`fingerprint`] of the checklist when the turn opened.
    start_fingerprint: u64,
    /// The once-per-turn redirect has fired.
    redirect_spent: bool,
    /// The checklist has been seen with items since the turn opened.
    list_seen: bool,
    /// Checklist stop blocks this turn. Never reset by a tool call.
    stop_blocks: u32,
    /// The tool calls of the turn's last step that did work, and of the steps
    /// after it that only kept the checklist.
    last_step: HashSet<String>,
    /// The texts of the items that a stopped turn left open and that were still
    /// open when this turn began. By text, because a rewrite of the list gives
    /// every item a new id.
    left_by_a_stop: HashSet<String>,
    /// Insertion order, for the bound.
    serial: u64,
}

impl TurnPlan {
    fn armed(&self) -> Option<MultiStep> {
        (self.list_was_empty && !self.list_seen && !self.redirect_spent)
            .then_some(self.signal)
            .flatten()
    }
}

#[derive(Debug, Default)]
struct Turns {
    plans: HashMap<String, TurnPlan>,
    serial: u64,
}

/// Per-session turn state for one [`Agent`].
///
/// ⚠ Owned by the agent, never process-global. Session ids are `YYYYMMDD_N`
/// per DATABASE, so two tests with their own stores routinely share one, and a
/// global keyed by it would let one test's turn arm another test's gate.
#[derive(Debug, Default)]
pub(crate) struct PlanningRegistry {
    turns: std::sync::Mutex<Turns>,
}

impl PlanningRegistry {
    fn lock(&self) -> std::sync::MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace the session's state with `plan`, or clear it when the gate does
    /// not run this turn.
    fn begin(&self, session_id: &str, plan: Option<TurnPlan>) {
        let mut turns = self.lock();
        let Some(mut plan) = plan else {
            turns.plans.remove(session_id);
            return;
        };
        turns.serial += 1;
        plan.serial = turns.serial;
        turns.plans.insert(session_id.to_string(), plan);
        while turns.plans.len() > MAX_TRACKED_SESSIONS {
            let Some(oldest) = turns
                .plans
                .iter()
                .min_by_key(|(_, plan)| plan.serial)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            turns.plans.remove(&oldest);
        }
    }

    /// The turn's signal while the reminder and the redirect are live: a
    /// multi-step prompt, a list that was empty and has not been seen since,
    /// and the redirect not yet spent.
    fn armed(&self, session_id: &str) -> Option<MultiStep> {
        self.lock().plans.get(session_id).and_then(TurnPlan::armed)
    }

    fn note_list_exists(&self, session_id: &str) {
        if let Some(plan) = self.lock().plans.get_mut(session_id) {
            plan.list_seen = true;
        }
    }

    /// Spend the turn's one redirect. `None` when it is not armed — including
    /// when it already fired, which is the once-per-turn bound.
    fn spend_redirect(&self, session_id: &str) -> Option<MultiStep> {
        let mut turns = self.lock();
        let plan = turns.plans.get_mut(session_id)?;
        let signal = plan.armed()?;
        plan.redirect_spent = true;
        Some(signal)
    }

    /// `(start fingerprint, stop blocks so far)`, when the gate runs.
    fn stop_state(&self, session_id: &str) -> Option<(u64, u32)> {
        self.lock()
            .plans
            .get(session_id)
            .map(|plan| (plan.start_fingerprint, plan.stop_blocks))
    }

    /// Remember the calls of the step that is about to run. The transcript
    /// cannot say which calls were one step: each is stored beside its answer.
    fn note_step(&self, session_id: &str, requests: &[ToolRequest]) {
        let works = |request: &ToolRequest| {
            request
                .tool_call
                .as_ref()
                .is_ok_and(|call| !is_todo_tool_name(&call.name))
        };
        if let Some(plan) = self.lock().plans.get_mut(session_id) {
            if requests.iter().any(works) {
                plan.last_step.clear();
            }
            plan.last_step
                .extend(requests.iter().map(|request| request.id.clone()));
        }
    }

    fn last_step(&self, session_id: &str) -> HashSet<String> {
        self.lock()
            .plans
            .get(session_id)
            .map(|plan| plan.last_step.clone())
            .unwrap_or_default()
    }

    fn left_by_a_stop(&self, session_id: &str) -> HashSet<String> {
        self.lock()
            .plans
            .get(session_id)
            .map(|plan| plan.left_by_a_stop.clone())
            .unwrap_or_default()
    }

    fn record_stop_block(&self, session_id: &str) {
        if let Some(plan) = self.lock().plans.get_mut(session_id) {
            plan.stop_blocks += 1;
        }
    }
}

/// A stable fingerprint of a checklist — plan, ids, statuses and texts — so the
/// stop check can tell "this turn worked the list" from "the list is left over
/// from an earlier turn". An absent list and an empty one read the same.
fn fingerprint(state: Option<&TodoState>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    state
        .map(TodoState::render)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

// ---------------------------------------------------------------------------
// Texts
// ---------------------------------------------------------------------------

/// The MOIM line a multi-step turn carries while its checklist is empty.
fn reminder_text(signal: MultiStep) -> String {
    format!(
        "Planning required: this request has {}, and your checklist is empty. Before you do \
         anything else, call `{TODO_WRITE_TOOL_NAME}` with one `- [ ]` item per step, or put \
         the steps in the `todo.add` field of your first tool call. Until the checklist exists, \
         the first other tool call you make this turn will be refused.",
        signal.describe()
    )
}

/// What a redirected call returns to the model.
fn redirect_reason(signal: MultiStep) -> String {
    format!(
        "Not run: this request has {}, and the checklist is still empty, so Biorouter needs \
         the plan first. Call `{TODO_WRITE_TOOL_NAME}` with one `- [ ]` item per step, then \
         make this call again. This refusal happens once per turn: if you have a reason not \
         to keep a checklist for this request, say so in your reply and repeat the call — it \
         will run.",
        signal.describe()
    )
}

fn status_label(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Pending => "not started",
        TodoStatus::InProgress => "in progress",
        TodoStatus::Blocked => "blocked",
        TodoStatus::Completed => "completed",
    }
}

fn id_list<'a>(items: impl IntoIterator<Item = &'a TodoItem>) -> String {
    const SHOWN: usize = 6;
    let ids: Vec<String> = items
        .into_iter()
        .map(|item| format!("#{}", item.id))
        .collect();
    if ids.len() > SHOWN {
        format!("{}, …", ids[..SHOWN].join(", "))
    } else {
        ids.join(", ")
    }
}

/// The notice for a turn that ends with the checklist open because the stop
/// check has spent its budget.
fn give_up_notice(open: usize) -> String {
    format!(
        "📋 The checklist still has {open} unfinished item(s) after {STOP_HOOK_BLOCK_CAP} \
         reminders; finishing anyway."
    )
}

// ---------------------------------------------------------------------------
// The redirect
// ---------------------------------------------------------------------------

/// Which calls in one batch the redirect refuses: every call except the Todo
/// tools and the workflow's structured-output tool — and none at all when the
/// batch itself seeds the checklist, because the plan then lands in the same
/// step as the work. A call whose ride-along `todo` field adds items seeds it
/// too: that is the cheapest way to plan, one request for the plan and the
/// first step. A malformed call is left alone; it fails on its own.
fn redirect_targets(requests: &[ToolRequest]) -> Vec<String> {
    let calls: Vec<(&str, &str)> = requests
        .iter()
        .filter_map(|request| {
            let call = request.tool_call.as_ref().ok()?;
            Some((request.id.as_str(), call.name.as_ref()))
        })
        .collect();
    if calls
        .iter()
        .any(|(_, name)| CHECKLIST_SEEDING_TOOLS.contains(name))
        || requests.iter().any(seeds_by_todo_sidecar)
    {
        return Vec::new();
    }
    calls
        .into_iter()
        .filter(|(_, name)| !is_todo_tool_name(name) && *name != FINAL_OUTPUT_TOOL_NAME)
        .map(|(id, _)| id.to_string())
        .collect()
}

/// Does this call's ride-along `todo` field add items to the checklist?
fn seeds_by_todo_sidecar(request: &ToolRequest) -> bool {
    let Ok(call) = request.tool_call.as_ref() else {
        return false;
    };
    if !crate::agents::todo_extension::tool_takes_todo_sidecar(call.name.as_ref()) {
        return false;
    }
    let Some(sidecar) = call
        .arguments
        .as_ref()
        .and_then(|args| args.get(crate::agents::todo_extension::TODO_SIDECAR_FIELD))
    else {
        return false;
    };
    // The model sometimes sends the object stringified; the sidecar reader
    // accepts that, so this does too.
    let parsed;
    let sidecar = match sidecar {
        serde_json::Value::String(raw) => match serde_json::from_str(raw) {
            Ok(value) => {
                parsed = value;
                &parsed
            }
            Err(_) => return false,
        },
        other => other,
    };
    match sidecar.get("add") {
        Some(serde_json::Value::Array(items)) => !items.is_empty(),
        Some(serde_json::Value::String(item)) => !item.trim().is_empty(),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// The stop check
// ---------------------------------------------------------------------------

/// What the stop check found wrong with ending the turn now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChecklistObjection {
    /// For the model: every unfinished item, and the two ways out.
    feedback: String,
    /// For the user.
    notice: String,
    /// How many items are unfinished.
    open: usize,
}

/// The turn may not end while `state` has an item still to work on (not
/// started or in progress), unless `final_text` names every such item, by
/// `#N` id or by its text.
///
/// An item marked blocked never holds the turn: the agent has already said it
/// is stuck on something outside its reach, and the checklist shows the user
/// so. A list whose only unfinished items are blocked therefore ends cleanly
/// instead of being sent back until the reply happens to name each one. The
/// blocked items are still listed in an objection's feedback, so the model
/// sees the whole list it is being asked about.
///
/// The feedback asks for a reason too, but only the naming is checked: a
/// deterministic check cannot tell a reason from a status recap, and a named
/// item is one the user can see was left open, which is the point.
///
/// `declined` is true when a person declined a call since they last wrote. The
/// model is then never told to finish the work, which could need what was declined.
///
/// `left_by_a_stop` holds the texts of the items that a stopped turn left open. The
/// model is not told to finish those either: it would run again what the person stopped.
fn checklist_objection(
    state: &TodoState,
    final_text: &str,
    declined: bool,
    left_by_a_stop: &HashSet<String>,
) -> Option<ChecklistObjection> {
    // The status each item READS as, so the current item says "in progress"
    // although it was never marked so (`TodoState::derived_active_index`).
    let items: Vec<(&TodoItem, TodoStatus)> =
        state.items.iter().zip(state.effective_statuses()).collect();
    let open: Vec<(&TodoItem, TodoStatus)> = items
        .iter()
        .copied()
        .filter(|(_, status)| matches!(status, TodoStatus::Pending | TodoStatus::InProgress))
        .collect();
    if open.is_empty() {
        return None;
    }
    let final_words = words(final_text);
    if open
        .iter()
        .all(|(item, _)| names_item(final_text, &final_words, item))
    {
        return None;
    }
    let blocked: Vec<(&TodoItem, TodoStatus)> = items
        .iter()
        .copied()
        .filter(|(_, status)| *status == TodoStatus::Blocked)
        .collect();
    let listed = item_lines(&open);
    let blocked_listed = if blocked.is_empty() {
        String::new()
    } else {
        format!(
            "Marked blocked, which does not hold the turn:\n{}\n",
            item_lines(&blocked)
        )
    };
    let (stopped, others): (Vec<&TodoItem>, Vec<&TodoItem>) = open
        .iter()
        .map(|(item, _)| *item)
        .partition(|item| left_by_a_stop.contains(&item.text));
    if declined || !stopped.is_empty() {
        let mut rules = String::new();
        if declined {
            rules.push_str(
                "The user declined an operation in this turn. Do not do it another way. You may \
                 do the items that do not need it. ",
            );
        } else if !others.is_empty() {
            rules.push_str(&format!("Finish {}. ", id_list(others)));
        }
        if !stopped.is_empty() {
            rules.push_str(&format!(
                "An earlier turn ended before it finished, and left {} open. Do not work on \
                 that, unless the user's last message before this one asks you to go on with \
                 it: then go on. ",
                id_list(stopped)
            ));
        }
        return Some(ChecklistObjection {
            feedback: format!(
                "Before you finish: your checklist still has {} unfinished item(s):\n{listed}\n\
                 {blocked_listed}{rules}\
                 End your turn with a message that names each item left open by its #N id and \
                 says why it is not done.",
                open.len()
            ),
            notice: format!(
                "📋 The checklist still has {} unfinished item(s) ({}); asking the agent to say \
                 what is left.",
                open.len(),
                id_list(open.iter().map(|(item, _)| *item))
            ),
            open: open.len(),
        });
    }
    Some(ChecklistObjection {
        feedback: format!(
            "Before you finish: your checklist still has {} unfinished item(s):\n{listed}\n\
             {blocked_listed}\
             Finish the work, and report what is done in the `todo` field of your next tool \
             call (or, if no call is left, one `todo__todo_update` with all of them in \
             `updates`). If an item is waiting on something outside your reach, mark it \
             `blocked` with `todo__todo_update`; a blocked item does not hold the turn. If an \
             item cannot or should not be done now, end your turn with a message that names \
             each unfinished item by its #N id and says why it is not done.",
            open.len()
        ),
        notice: format!(
            "📋 The checklist still has {} unfinished item(s) ({}); asking the agent to finish \
             them or say why not.",
            open.len(),
            id_list(open.iter().map(|(item, _)| *item))
        ),
        open: open.len(),
    })
}

/// One `- #N (status) text` line per item, each with the status it reads as.
fn item_lines(items: &[(&TodoItem, TodoStatus)]) -> String {
    items
        .iter()
        .map(|(item, status)| format!("- #{} ({}) {}", item.id, status_label(*status), item.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn names_item(final_text: &str, final_words: &[String], item: &TodoItem) -> bool {
    mentions_id(final_text, &item.id) || contains_words(final_words, &words(&item.text))
}

/// `#3` names item 3; `#30` does not.
fn mentions_id(text: &str, id: &str) -> bool {
    let needle = format!("#{id}");
    text.match_indices(&needle).any(|(at, _)| {
        !text
            .get(at + needle.len()..)
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit())
    })
}

fn contains_words(haystack: &[String], needle: &[String]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Does this answer say that a person declined the call, or one a script made?
///
/// Only a failed call whose text starts with that sentence says so. A result that
/// quotes it, such as a file or a page that holds it, is a tool's answer.
fn is_a_persons_no(response: &ToolResponse) -> bool {
    match &response.tool_result {
        Ok(result) if result.is_error == Some(true) => result
            .content
            .iter()
            .find_map(|content| content.as_text())
            .is_some_and(|text| says_a_person_declined(&text.text)),
        Ok(_) => false,
        Err(error) => says_a_person_declined(&error.message),
    }
}

/// Did a person decline a call since they last wrote in the chat?
fn declined_since_the_person_wrote(conversation: &Conversation) -> bool {
    for message in conversation.messages().iter().rev() {
        let mut wrote = false;
        for content in &message.content {
            match content {
                MessageContent::ToolResponse(response) if is_a_persons_no(response) => {
                    return true;
                }
                MessageContent::Text(_) => wrote = true,
                _ => {}
            }
        }
        // What Biorouter itself says to the model is hidden from the person.
        if wrote && message.role == Role::User && message.is_user_visible() {
            return false;
        }
    }
    false
}

/// Was the last turn that did some work stopped, or cut off, before it finished? Its last
/// row says so ([`closes_a_turn`]). A turn without a tool call, a command that Biorouter
/// answered and a prompt that a hook refused left the checklist as it was, so they are
/// passed over. `/clear` takes that turn out of the chat and keeps its checklist, so it
/// counts like a stop.
fn the_last_work_was_stopped(rows: &[Message]) -> bool {
    let clears_the_chat = |row: &Message| {
        row.role == Role::User
            && !row.is_agent_visible()
            && row.as_concat_text().split_whitespace().next() == Some("/clear")
    };
    let ends_the_work = |row: &Message| closes_a_turn(row) || clears_the_chat(row);
    rows.iter()
        .rev()
        .find(|row| ends_the_work(row) || row.is_tool_call())
        .is_some_and(ends_the_work)
}

/// The texts of the items that are not started or in progress.
fn open_texts(state: &TodoState) -> HashSet<String> {
    state
        .items
        .iter()
        .filter(|item| matches!(item.status, TodoStatus::Pending | TodoStatus::InProgress))
        .map(|item| item.text.clone())
        .collect()
}

/// Did a person decline a call of `step`, with nothing else done after it?
fn a_person_declined(conversation: &Conversation, step: &HashSet<String>) -> bool {
    // By id, because some providers use the same few ids in every step: the last
    // answer is the one that stands.
    let mut declined = HashSet::new();
    for content in conversation
        .messages()
        .iter()
        .flat_map(|message| &message.content)
    {
        match content {
            MessageContent::ToolRequest(request) => {
                // Work that is in no step this gate was shown.
                if !step.contains(&request.id) {
                    declined.clear();
                }
            }
            MessageContent::ToolResponse(response) if step.contains(&response.id) => {
                if is_a_persons_no(response) {
                    declined.insert(response.id.as_str());
                } else {
                    declined.remove(response.id.as_str());
                }
            }
            _ => {}
        }
    }
    !declined.is_empty()
}

/// The text of the turn's final answer: every assistant message after the
/// last user-role message. A tool result and a steer are user-role here, so
/// this is exactly what the model said since it last heard anything.
fn final_reply_text(conversation: &Conversation) -> String {
    let messages = conversation.messages();
    let start = messages
        .iter()
        .rposition(|message| message.role == Role::User)
        .map_or(0, |index| index + 1);
    messages[start..]
        .iter()
        .filter(|message| message.role == Role::Assistant)
        .map(|message| message.as_concat_text())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The checklist half of a turn's stop decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ChecklistStop {
    /// Nothing to say: the gate does not run, the turn did not work the list,
    /// or every item is completed or named.
    Clear,
    /// Keep working: `feedback` to the model, `notice` to the user.
    Block { feedback: String, notice: String },
    /// Still open, but the per-turn budget is spent: finish, and say so.
    GiveUp { notice: String },
}

// ---------------------------------------------------------------------------
// The agent's side
// ---------------------------------------------------------------------------

impl Agent {
    /// Open this turn's gate state, once per reply, before the loop starts.
    ///
    /// `session` is the row `reply` read at the top of the turn, so its
    /// `extension_data` is the checklist as the turn found it.
    pub(super) fn begin_planning_turn(
        &self,
        session: &Session,
        signal: Option<MultiStep>,
        tools: &[Tool],
        toolshim_tools: &[Tool],
        bridge_surface: bool,
    ) {
        let enforced = enforcement_applies(
            self.config.biorouter_mode.get(),
            session.session_type == SessionType::SubAgent,
            bridge_surface,
            // A toolshim turn hands the provider no tools and keeps them here.
            tools
                .iter()
                .chain(toolshim_tools)
                .map(|tool| tool.name.as_ref()),
        );
        if !enforced {
            tracing::debug!(session_id = %session.id, "planning gate: not in scope for this turn");
            self.planning.begin(&session.id, None);
            return;
        }
        // An unreadable blob (a newer build wrote it) counts as a list that
        // exists: the gate never nags about a checklist it cannot see.
        let (list_was_empty, start_fingerprint, mut left_by_a_stop) =
            match TodoState::try_load(&session.extension_data) {
                Ok(state) => (
                    state.as_ref().is_none_or(|state| state.items.is_empty()),
                    fingerprint(state.as_ref()),
                    state.as_ref().map(open_texts).unwrap_or_default(),
                ),
                Err(_) => (false, fingerprint(None), HashSet::new()),
            };
        let rows = session.conversation.as_ref().map(Conversation::messages);
        if !rows.is_some_and(|rows| the_last_work_was_stopped(rows)) {
            // What an earlier stop left open stays so until it is done.
            let before = self.planning.left_by_a_stop(&session.id);
            left_by_a_stop.retain(|text| before.contains(text));
        }
        // The one line that says, from outside, whether this turn is gated:
        // a private provider's request log is metadata-only, so neither the
        // reminder nor the prompt clause can be read back from it. Carries the
        // signal's kind and counts, never the prompt.
        match signal.filter(|_| list_was_empty) {
            Some(signal) => tracing::info!(
                session_id = %session.id,
                ?signal,
                "planning gate: multi-step turn with an empty checklist; reminder and redirect armed"
            ),
            None => tracing::debug!(
                session_id = %session.id,
                ?signal,
                list_was_empty,
                "planning gate: in scope, not armed (stop check only)"
            ),
        }
        self.planning.begin(
            &session.id,
            Some(TurnPlan {
                signal,
                list_was_empty,
                start_fingerprint,
                redirect_spent: false,
                list_seen: false,
                stop_blocks: 0,
                last_step: HashSet::new(),
                left_by_a_stop,
                serial: 0,
            }),
        );
    }

    /// The reminder for this provider call, while the turn is armed and the
    /// checklist is still empty.
    pub(super) async fn planning_reminder(&self, session_id: &str) -> Option<String> {
        let signal = self.planning.armed(session_id)?;
        if self.checklist_exists(session_id).await {
            self.planning.note_list_exists(session_id);
            tracing::debug!(
                session_id,
                "planning gate: checklist exists; reminder and redirect disarmed"
            );
            return None;
        }
        tracing::debug!(
            session_id,
            "planning gate: reminder added to this call's context"
        );
        Some(reminder_text(signal))
    }

    /// The once-per-turn redirect, as inspection results the permission merge
    /// turns into ordinary refusals. Empty unless the turn is armed, the batch
    /// has a call to refuse, and the checklist is still empty.
    pub(super) async fn planning_gate_denials(
        &self,
        session_id: &str,
        requests: &[ToolRequest],
    ) -> Vec<InspectionResult> {
        self.planning.note_step(session_id, requests);
        if self.planning.armed(session_id).is_none() {
            return Vec::new();
        }
        let targets = redirect_targets(requests);
        if targets.is_empty() {
            return Vec::new();
        }
        if self.checklist_exists(session_id).await {
            self.planning.note_list_exists(session_id);
            return Vec::new();
        }
        let Some(signal) = self.planning.spend_redirect(session_id) else {
            return Vec::new();
        };
        tracing::info!(
            session_id,
            refused = targets.len(),
            "planning gate: redirected the turn's first tool batch to todo_write"
        );
        let reason = redirect_reason(signal);
        targets
            .into_iter()
            .map(|tool_request_id| InspectionResult {
                tool_request_id,
                action: InspectionAction::Deny,
                reason: reason.clone(),
                confidence: 1.0,
                inspector_name: PLANNING_GATE_NAME.to_string(),
                finding_id: None,
            })
            .collect()
    }

    /// Whether the turn may end with the checklist as it stands. `stopped` is
    /// true when the person pressed Stop.
    pub(super) async fn checklist_stop(
        &self,
        session_id: &str,
        conversation: &Conversation,
        stopped: bool,
    ) -> ChecklistStop {
        let Some((start_fingerprint, blocks)) = self.planning.stop_state(session_id) else {
            return ChecklistStop::Clear;
        };
        let reply = final_reply_text(conversation);
        // A person ended the work, and the reply says something about it. The
        // list keeps its open items for the next turn.
        if stopped
            || (!reply.trim().is_empty()
                && a_person_declined(conversation, &self.planning.last_step(session_id)))
        {
            tracing::info!(
                session_id,
                stopped,
                "planning gate: a person ended the work; the turn may end"
            );
            return ChecklistStop::Clear;
        }
        // Disabled mid-turn: no tool left to finish the list with.
        if !self
            .extension_manager
            .is_extension_enabled(crate::agents::todo_extension::EXTENSION_NAME)
            .await
        {
            return ChecklistStop::Clear;
        }
        // Fail open on a read error or a blob this build cannot parse: a check
        // that cannot see the list does not keep a turn alive on its behalf.
        let Ok(session) = self
            .config
            .session_manager
            .get_session(session_id, false)
            .await
        else {
            return ChecklistStop::Clear;
        };
        let Ok(Some(state)) = TodoState::try_load(&session.extension_data) else {
            return ChecklistStop::Clear;
        };
        if fingerprint(Some(&state)) == start_fingerprint {
            // Not this turn's list: left over from an earlier turn and untouched.
            return ChecklistStop::Clear;
        }
        let declined = declined_since_the_person_wrote(conversation);
        let left_by_a_stop = self.planning.left_by_a_stop(session_id);
        let Some(objection) = checklist_objection(&state, &reply, declined, &left_by_a_stop) else {
            return ChecklistStop::Clear;
        };
        if blocks >= STOP_HOOK_BLOCK_CAP {
            tracing::info!(
                session_id,
                open = objection.open,
                "planning gate: checklist still open at the stop-check cap; letting the turn end"
            );
            return ChecklistStop::GiveUp {
                notice: give_up_notice(objection.open),
            };
        }
        self.planning.record_stop_block(session_id);
        tracing::info!(
            session_id,
            open = objection.open,
            block = blocks + 1,
            "planning gate: sent the turn back to finish or name its open checklist items"
        );
        ChecklistStop::Block {
            feedback: objection.feedback,
            notice: objection.notice,
        }
    }

    /// Does the session's checklist have items right now? `true` on any error
    /// or an unreadable blob, so neither the reminder nor the redirect ever
    /// fires on a list it could not read.
    async fn checklist_exists(&self, session_id: &str) -> bool {
        match self
            .config
            .session_manager
            .get_session(session_id, false)
            .await
        {
            Ok(session) => match TodoState::try_load(&session.extension_data) {
                Ok(state) => state.is_some_and(|state| !state.items.is_empty()),
                Err(_) => true,
            },
            Err(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use rmcp::model::CallToolRequestParams;

    // -- classifier -------------------------------------------------------

    #[test]
    fn a2ui_self_test_allows_its_single_display_call_without_a_checklist() {
        use crate::workflow::build_workflow::build_workflow_from_template;
        let workflow = build_workflow_from_template(
            include_str!("../../../../biorouter-self-test.yaml").to_owned(),
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            vec![
                ("test_phases".to_owned(), "a2ui".to_owned()),
                ("parallel_tests".to_owned(), "false".to_owned()),
                ("cleanup_after".to_owned(), "false".to_owned()),
                ("workspace_dir".to_owned(), "/tmp/selftest-qa".to_owned()),
            ],
            None::<fn(&str, &str) -> anyhow::Result<String>>,
        )
        .unwrap();
        let prompt = workflow.prompt.expect("A2UI fixture");
        assert!(prompt.contains("a2ui__present_surface"));
        assert!(prompt.contains("Do not call any other tool"));
        assert_eq!(classify_request(&prompt), None);
    }

    #[test]
    fn the_classifier_recognises_requests_that_have_several_steps() {
        let cases: &[(&str, MultiStep)] = &[
            (
                "1. create a temp dir 2. write hello.txt into it 3. count its bytes 4. delete it",
                MultiStep::List { items: 4 },
            ),
            (
                "1. Create a temp dir\n2. Write hello.txt into it\n3. Count its bytes\n4. Delete it",
                MultiStep::List { items: 4 },
            ),
            (
                "Please do the following:\n- clone the repo\n- build it\n- run the tests",
                MultiStep::List { items: 3 },
            ),
            (
                "Step 1: fetch the data. Step 2: plot it.",
                MultiStep::List { items: 2 },
            ),
            (
                "Build a landing page with: 1. a header 2. a pricing table 3. a footer",
                MultiStep::List { items: 3 },
            ),
            (
                "Create a temp dir, write hello.txt into it, count its bytes and delete it.",
                MultiStep::Instructions { count: 4 },
            ),
            (
                "Download the CSV, clean the missing values, and plot the distribution.",
                MultiStep::Instructions { count: 3 },
            ),
            (
                "Create the directory, then write hello.txt into it.",
                MultiStep::Sequenced { count: 2 },
            ),
            (
                "First download the dataset. After that, normalize the columns.",
                MultiStep::Sequenced { count: 2 },
            ),
            (
                "Can you run the tests and then fix any failures?",
                MultiStep::Sequenced { count: 2 },
            ),
            (
                "Write a script that downloads the data, then plot the results",
                MultiStep::Sequenced { count: 2 },
            ),
        ];
        for (prompt, expected) in cases {
            assert_eq!(
                classify_request(prompt),
                Some(*expected),
                "should read as several steps: {prompt:?}"
            );
        }
    }

    #[test]
    fn the_classifier_leaves_single_asks_questions_and_pasted_lists_alone() {
        let cases = [
            "",
            "   ",
            "What is the capital of France?",
            "Fix the typo in README.md",
            "Read README.md and tell me what this project does",
            "Explain the steps of glycolysis",
            "If the build fails then fix it",
            "Python 3.12 is out. Should I upgrade?",
            "Thanks, that worked!",
            "Which is better? 1. Postgres 2. SQLite",
            "Summarize this paper: 1. Introduction 2. Methods 3. Results",
            // Two instructions and no word that sequences them.
            "Create a new branch and commit these changes",
            // One task with requirements, described in the third person.
            "Please write a function that parses the file, validates each row, and saves it",
            // A how-to question names steps it does not want performed.
            "Can you tell me how to create a directory, write a file and then delete it in bash?",
            "How do I: 1. create a venv 2. install the deps 3. run the tests?",
            // Steps inside a code fence are pasted data.
            "Why does this fail?\n```\n1. open the file\n2. write the header\n3. close it\n```",
        ];
        for prompt in cases {
            assert_eq!(
                classify_request(prompt),
                None,
                "should not read as several steps: {prompt:?}"
            );
        }
    }

    // -- scope ------------------------------------------------------------

    #[test]
    fn the_gate_runs_only_where_it_can_do_what_it_says() {
        let roster = ["developer__shell", TODO_WRITE_TOOL_NAME];
        assert!(enforcement_applies(
            BioRouterMode::Auto,
            false,
            false,
            roster
        ));
        assert!(enforcement_applies(
            BioRouterMode::Approve,
            false,
            false,
            roster
        ));
        // No tool runs in Chat mode, so there is nothing to redirect.
        assert!(!enforcement_applies(
            BioRouterMode::Chat,
            false,
            false,
            roster
        ));
        assert!(!enforcement_applies(
            BioRouterMode::Auto,
            true,
            false,
            roster
        ));
        assert!(!enforcement_applies(
            BioRouterMode::Auto,
            false,
            true,
            roster
        ));
        // The capability is off, or its seeding tool is not granted.
        assert!(!enforcement_applies(
            BioRouterMode::Auto,
            false,
            false,
            ["developer__shell", "todo__todo_update"]
        ));
    }

    // -- the redirect -----------------------------------------------------

    fn request(id: &str, name: &str) -> ToolRequest {
        ToolRequest {
            id: id.to_string(),
            tool_call: Ok(CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_string().into(),
                arguments: Some(serde_json::Map::new()),
            }),
            metadata: None,
            tool_meta: None,
        }
    }

    #[test]
    fn the_redirect_refuses_every_non_todo_call_unless_the_batch_seeds_the_list() {
        assert_eq!(
            redirect_targets(&[
                request("a", "developer__shell"),
                request("b", "fixture__step")
            ]),
            vec!["a".to_string(), "b".to_string()]
        );
        // The plan lands in the same step as the work: let the batch run.
        for seeding in CHECKLIST_SEEDING_TOOLS {
            assert!(
                redirect_targets(&[request("a", seeding), request("b", "developer__shell")])
                    .is_empty(),
                "{seeding} seeds the checklist"
            );
        }
        // A plan with no checklist does not satisfy the gate, and is not refused.
        assert_eq!(
            redirect_targets(&[
                request("a", "todo__plan_write"),
                request("b", "developer__shell")
            ]),
            vec!["b".to_string()]
        );
        assert!(redirect_targets(&[request("a", FINAL_OUTPUT_TOOL_NAME)]).is_empty());
        assert!(redirect_targets(&[request("a", "todo__todo_update")]).is_empty());
    }

    fn request_with(id: &str, name: &str, arguments: serde_json::Value) -> ToolRequest {
        let mut request = request(id, name);
        if let Ok(call) = request.tool_call.as_mut() {
            call.arguments = arguments.as_object().cloned();
        }
        request
    }

    /// Items sent in the ride-along `todo.add` of the first real call seed the
    /// checklist in that same request, so the gate lets the batch run; a
    /// sidecar that only reports progress, or sits on a tool that has none,
    /// does not.
    #[test]
    fn a_todo_sidecar_that_adds_items_seeds_the_list() {
        for todo in [
            serde_json::json!({"add": ["survey", "build", "verify"]}),
            serde_json::json!("{\"add\": [\"survey\", \"build\"]}"),
            serde_json::json!({"add": "survey"}),
        ] {
            let batch = [request_with(
                "a",
                "code_execution__execute_code",
                serde_json::json!({"code": "1", "todo": todo.clone()}),
            )];
            assert!(redirect_targets(&batch).is_empty(), "{todo}");
        }
        for (name, todo) in [
            (
                "code_execution__execute_code",
                serde_json::json!({"done": [1]}),
            ),
            (
                "code_execution__execute_code",
                serde_json::json!({"add": []}),
            ),
            (
                "code_execution__execute_code",
                serde_json::json!("not json"),
            ),
            ("fixture__step", serde_json::json!({"add": ["x"]})),
        ] {
            let batch = [request_with(
                "a",
                name,
                serde_json::json!({"todo": todo.clone()}),
            )];
            assert_eq!(
                redirect_targets(&batch),
                vec!["a".to_string()],
                "{name} {todo}"
            );
        }
    }

    // -- turn state -------------------------------------------------------

    fn plan(signal: Option<MultiStep>, list_was_empty: bool) -> TurnPlan {
        TurnPlan {
            signal,
            list_was_empty,
            start_fingerprint: fingerprint(None),
            redirect_spent: false,
            list_seen: false,
            stop_blocks: 0,
            last_step: HashSet::new(),
            left_by_a_stop: HashSet::new(),
            serial: 0,
        }
    }

    #[test]
    fn the_redirect_is_spent_once_and_the_list_disarms_the_gate() {
        let registry = PlanningRegistry::default();
        let steps = Some(MultiStep::List { items: 4 });

        registry.begin("s", Some(plan(steps, true)));
        assert_eq!(registry.armed("s"), steps);
        assert_eq!(registry.spend_redirect("s"), steps);
        assert_eq!(registry.spend_redirect("s"), None, "once per turn");
        assert_eq!(registry.armed("s"), None, "no reminder after the refusal");

        // A new turn re-arms it.
        registry.begin("s", Some(plan(steps, true)));
        assert_eq!(registry.armed("s"), steps);
        registry.note_list_exists("s");
        assert_eq!(registry.armed("s"), None);
        assert_eq!(registry.spend_redirect("s"), None);

        // A one-line turn, or a list that already existed, never arms.
        registry.begin("s", Some(plan(None, true)));
        assert_eq!(registry.armed("s"), None);
        registry.begin("s", Some(plan(steps, false)));
        assert_eq!(registry.armed("s"), None);
        // …but the stop check still has its baseline.
        assert!(registry.stop_state("s").is_some());

        // A turn the gate does not run for leaves nothing behind.
        registry.begin("s", None);
        assert_eq!(registry.stop_state("s"), None);
    }

    #[test]
    fn the_registry_is_bounded_and_evicts_the_oldest_session() {
        let registry = PlanningRegistry::default();
        for n in 0..(MAX_TRACKED_SESSIONS + 10) {
            registry.begin(&format!("s{n}"), Some(plan(None, true)));
        }
        let turns = registry.lock();
        assert_eq!(turns.plans.len(), MAX_TRACKED_SESSIONS);
        assert!(!turns.plans.contains_key("s0"));
        assert!(turns
            .plans
            .contains_key(&format!("s{}", MAX_TRACKED_SESSIONS + 9)));
    }

    // -- the stop check ---------------------------------------------------

    fn checklist(markdown: &str) -> TodoState {
        let mut state = TodoState::default();
        state.set_from_markdown(markdown);
        state
    }

    /// The check in a turn in which nobody declined anything.
    fn checklist_objection(state: &TodoState, final_text: &str) -> Option<ChecklistObjection> {
        super::checklist_objection(state, final_text, false, &HashSet::new())
    }

    /// After a decline the open items must still be named, and nothing tells the
    /// model to do the work.
    #[test]
    fn after_a_decline_the_model_is_asked_to_name_the_items_and_not_to_finish_them() {
        let state = checklist("- [x] one\n- [ ] two\n- [!] three");
        let objection = super::checklist_objection(&state, "All done!", true, &HashSet::new())
            .expect("one item is open");
        assert_eq!(objection.open, 1);
        for part in ["#2 (in progress) two", "#3 (blocked) three", "another way"] {
            assert!(
                objection.feedback.contains(part),
                "{part}: {}",
                objection.feedback
            );
        }
        for text in [&objection.feedback, &objection.notice] {
            assert!(!text.to_lowercase().contains("finish the work"), "{text}");
            assert!(!text.contains("to finish them"), "{text}");
        }
        assert!(super::checklist_objection(
            &state,
            "#2 needs what you declined.",
            true,
            &HashSet::new()
        )
        .is_none());
    }

    /// The work of a stopped turn is named and never ordered. The other open items are
    /// this turn's work, so they are held as always.
    #[test]
    fn items_a_stopped_turn_left_open_are_named_and_not_ordered() {
        let state = checklist("- [x] one\n- [ ] two\n- [ ] three");
        let ask = |left: &[&str], declined| {
            let left = left.iter().map(|text| text.to_string()).collect();
            super::checklist_objection(&state, "Marked.", declined, &left).expect("two are open")
        };

        let all = ask(&["two", "three"], false);
        assert!(all.feedback.contains("#2 (in progress) two"), "{all:?}");
        assert!(all.feedback.contains("left #2, #3 open"), "{all:?}");
        assert!(!all.feedback.contains("Finish"), "{all:?}");
        assert!(!all.notice.contains("to finish"), "{all:?}");
        // A person who said "go on" gets the work.
        assert!(all.feedback.contains("then go on"), "{all:?}");

        let one = ask(&["two"], false);
        assert!(one.feedback.contains("Finish #3. "), "{one:?}");
        assert!(one.feedback.contains("left #2 open"), "{one:?}");

        let declined = ask(&["two"], true);
        assert!(declined.feedback.contains("another way"), "{declined:?}");
        assert!(declined.feedback.contains("left #2 open"), "{declined:?}");
        assert!(!declined.feedback.contains("Finish"), "{declined:?}");
    }

    #[test]
    fn the_last_work_was_stopped_until_a_later_turn_did_some() {
        use crate::agents::stopped_turn::turn_stopped_note;
        let ask = |text: &str| Message::user().with_text(text);
        let answer = || Message::assistant().with_text("Done.");
        let note = || turn_stopped_note(false);
        let work = || {
            Message::assistant()
                .with_content(MessageContent::ToolRequest(request("a", "fixture__step")))
        };
        let after_a_stop = |between: Vec<Message>| {
            let mut rows = vec![ask("a"), work(), note()];
            rows.extend(between);
            rows.push(ask("b"));
            the_last_work_was_stopped(&rows)
        };
        assert!(after_a_stop(vec![]));
        // A command that Biorouter answered, a prompt that a hook refused, words that only
        // the model reads, and an answer in words did no work.
        for between in [
            vec![ask("/effort").user_only(), answer().user_only()],
            vec![ask("refused").user_only()],
            vec![ask("go on").agent_only()],
            vec![ask("why?"), answer()],
        ] {
            assert!(after_a_stop(between.clone()), "{between:?}");
        }
        assert!(!after_a_stop(vec![ask("go on"), work(), answer()]));
        assert!(!the_last_work_was_stopped(&[
            ask("a"),
            work(),
            answer(),
            ask("b")
        ]));
        // A compaction hides the old rows from the model. They still say it.
        let hidden = [ask("a"), work(), note()].map(Message::user_only);
        assert!(the_last_work_was_stopped(&hidden));
        // A cleared chat no longer holds the note.
        let cleared = [ask("/clear").user_only(), answer().user_only(), ask("b")];
        assert!(the_last_work_was_stopped(&cleared));
        // Neither does one whose first message was edited, but that asks for the work.
        assert!(!the_last_work_was_stopped(&[ask("a")]));
    }

    #[test]
    fn unfinished_items_block_the_stop_until_they_are_named() {
        let state = checklist(
            "- [x] create a temp dir\n- [x] write hello.txt into it\n\
             - [~] count its bytes\n- [ ] delete it",
        );

        let objection = checklist_objection(&state, "All done!").expect("two items are open");
        assert_eq!(objection.open, 2);
        assert!(objection
            .feedback
            .contains("#3 (in progress) count its bytes"));
        assert!(objection.feedback.contains("#4 (not started) delete it"));
        assert!(objection.feedback.contains("`todo` field"));
        assert!(objection.feedback.contains("todo__todo_update"));
        assert!(
            !objection.feedback.contains("marking each one"),
            "no per-item calls: {}",
            objection.feedback
        );
        assert!(objection.notice.contains("#3, #4"), "{}", objection.notice);

        // Naming only one of them is not enough.
        assert!(checklist_objection(&state, "#3 is still running.").is_some());
        // Every one, by id…
        assert!(checklist_objection(
            &state,
            "I stopped early: #3 needs the dir to exist and #4 would delete your data."
        )
        .is_none());
        // …or by its text.
        assert!(checklist_objection(
            &state,
            "I did not count its bytes, and I did not delete it: the disk is read-only."
        )
        .is_none());
        // `#30` is not `#3`.
        assert!(checklist_objection(&state, "#30 and #40 are open").is_some());
    }

    #[test]
    fn a_finished_or_empty_checklist_never_blocks() {
        assert!(checklist_objection(&checklist("- [x] one\n- [x] two"), "done").is_none());
        assert!(checklist_objection(&TodoState::default(), "done").is_none());
    }

    #[test]
    fn blocked_items_never_hold_the_turn_but_are_listed_beside_open_ones() {
        // Every unfinished item is blocked: the agent has already said it is
        // stuck, so the turn ends even though the reply names none of them.
        assert!(checklist_objection(
            &checklist("- [x] one\n- [!] ask the user\n- [!] wait for the upload"),
            "done"
        )
        .is_none());

        // One pending and one blocked: the pending one holds the turn, and the
        // feedback lists both so the model sees the whole list. The pending
        // item is the derived current item (a blocked one never is), so it
        // reads "in progress" although it was never marked so.
        let state = checklist("- [ ] write the report\n- [!] ask the user");
        let objection = checklist_objection(&state, "done").expect("a pending item is still open");
        assert_eq!(objection.open, 1, "only the pending item counts as open");
        assert!(
            objection
                .feedback
                .contains("#1 (in progress) write the report"),
            "{}",
            objection.feedback
        );
        assert!(objection.feedback.contains("#2 (blocked) ask the user"));
        assert!(
            objection
                .feedback
                .contains("Marked blocked, which does not hold the turn:\n- #2 (blocked)"),
            "{}",
            objection.feedback
        );
        assert!(objection.notice.contains("#1"), "{}", objection.notice);
        assert!(!objection.notice.contains("#2"), "{}", objection.notice);

        // Naming the pending one is enough; the blocked one needs no naming.
        assert!(checklist_objection(&state, "#1 needs data I do not have yet.").is_none());
        // Naming only the blocked one is not.
        assert!(checklist_objection(&state, "#2 is waiting on you.").is_some());

        // No blocked items: no blocked section in the feedback, but the model
        // is still told that marking an item blocked releases it.
        let objection = checklist_objection(&checklist("- [ ] one"), "done").expect("open");
        assert!(
            !objection.feedback.contains("Marked blocked"),
            "{}",
            objection.feedback
        );
        assert!(
            objection.feedback.contains(
                "mark it `blocked` with `todo__todo_update`; a blocked item does not hold the turn"
            ),
            "{}",
            objection.feedback
        );
    }

    /// The current item is derived, never stored, and the objection reads it
    /// the way the model and the person do.
    #[test]
    fn the_derived_current_item_reads_as_in_progress_in_the_objection() {
        let state = checklist("- [x] one\n- [ ] two\n- [ ] three");
        let objection = checklist_objection(&state, "done").expect("two are open");
        assert!(
            objection.feedback.contains("#2 (in progress) two"),
            "{}",
            objection.feedback
        );
        assert!(
            objection.feedback.contains("#3 (not started) three"),
            "{}",
            objection.feedback
        );
    }

    #[test]
    fn the_fingerprint_moves_with_any_change_and_not_otherwise() {
        let before = checklist("- [ ] one\n- [ ] two");
        let mut after = before.clone();
        assert_eq!(fingerprint(Some(&before)), fingerprint(Some(&after)));
        after.update_item("2", Some(TodoStatus::Completed), None);
        assert_ne!(fingerprint(Some(&before)), fingerprint(Some(&after)));
        assert_eq!(fingerprint(None), fingerprint(Some(&TodoState::default())));
    }

    #[test]
    fn the_final_reply_is_what_the_model_said_after_it_last_heard_anything() {
        let conversation = Conversation::new_unvalidated(vec![
            Message::user().with_text("do the thing"),
            Message::assistant().with_text("I'll start with #1"),
            Message::user().with_text("tool result"),
            Message::assistant().with_text("Finished #1."),
        ]);
        assert_eq!(final_reply_text(&conversation), "Finished #1.");
    }
}

/// The gate driven through the real reply loop: a scripted provider, the real
/// Todo capability, and an in-process fixture tool standing in for work.
#[cfg(test)]
mod agent_loop_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use futures::StreamExt;
    use rmcp::handler::server::router::tool::ToolRouter;
    use rmcp::handler::server::wrapper::Parameters;
    use rmcp::model::{CallToolRequestParams, CallToolResult, Content, ServerCapabilities};
    use rmcp::{object, tool, tool_handler, tool_router};

    use super::{a_person_declined, declined_since_the_person_wrote, ChecklistStop};
    use crate::agents::extension::ExtensionConfig;
    use crate::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
    use crate::config::permission::PermissionManager;
    use crate::config::BioRouterMode;
    use crate::conversation::message::{Message, MessageContent};
    use crate::conversation::Conversation;
    use crate::model::ModelConfig;
    use crate::permission::permission_confirmation::PrincipalType;
    use crate::permission::{Permission, PermissionConfirmation};
    use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
    use crate::providers::errors::ProviderError;
    use crate::session::extension_data::{TodoState, TodoStatus};
    use crate::session::session_manager::SessionType;
    use crate::session::SessionManager;
    use rmcp::model::Tool;

    /// The scripted reply that makes its provider call fail.
    const REQUEST_FAILS: &str = "(the request fails)";

    /// One scripted reply per provider call; records what each call was shown.
    struct ScriptedProvider {
        script: Vec<Message>,
        calls: AtomicUsize,
        seen: Mutex<Vec<(String, Vec<Message>)>>,
    }

    impl ScriptedProvider {
        fn new(script: Vec<Message>) -> Arc<Self> {
            Arc::new(Self {
                script,
                calls: AtomicUsize::new(0),
                seen: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        /// Every text the provider was shown on call `n` — the conversation,
        /// MOIM included — plus the tool results, flattened.
        fn shown(&self, n: usize) -> String {
            let seen = self.seen.lock().unwrap();
            seen[n]
                .1
                .iter()
                .flat_map(|message| message.content.iter())
                .map(|content| match content {
                    MessageContent::ToolResponse(response) => response
                        .tool_result
                        .as_ref()
                        .map(|result| {
                            result
                                .content
                                .iter()
                                .filter_map(|c| c.as_text().map(|t| t.text.clone()))
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default(),
                    other => other.as_text().map(str::to_string).unwrap_or_default(),
                })
                .collect::<Vec<_>>()
                .join("\n")
        }

        fn system_prompt(&self, n: usize) -> String {
            self.seen.lock().unwrap()[n].0.clone()
        }
    }

    #[async_trait::async_trait]
    impl Provider for ScriptedProvider {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            "scripted"
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail("scripted-model")
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            system: &str,
            messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen
                .lock()
                .unwrap()
                .push((system.to_string(), messages.to_vec()));
            let reply = self
                .script
                .get(n)
                .cloned()
                .unwrap_or_else(|| Message::assistant().with_text("(script exhausted)"));
            if reply.as_concat_text() == REQUEST_FAILS {
                return Err(ProviderError::RequestFailed("refused".to_string()));
            }
            Ok((
                reply,
                ProviderUsage::new(
                    "scripted-model".to_string(),
                    Usage::new(Some(10), Some(5), Some(15)),
                ),
            ))
        }
    }

    /// The work: one tool that counts how often it really ran.
    #[derive(Clone)]
    struct StepServer {
        tool_router: ToolRouter<Self>,
        runs: Arc<AtomicUsize>,
    }

    /// A step number, so a script that calls the tool many times does not trip
    /// the repetition guard — a different gate, with its own tests.
    #[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
    struct StepArgs {
        #[serde(default)]
        n: u32,
    }

    #[tool_router(router = tool_router)]
    impl StepServer {
        fn new(runs: Arc<AtomicUsize>) -> Self {
            Self {
                tool_router: Self::tool_router(),
                runs,
            }
        }

        #[tool(description = "Do one step of the fixture task")]
        fn step(&self, args: Parameters<StepArgs>) -> Result<CallToolResult, rmcp::ErrorData> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            Ok(CallToolResult::success(vec![Content::text(format!(
                "step {} done",
                args.0.n
            ))]))
        }

        /// Runs nothing: it is here to be asked about.
        #[tool(description = "Pretend to run a command")]
        fn shell(&self, args: Parameters<ShellArgs>) -> Result<CallToolResult, rmcp::ErrorData> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            Ok(CallToolResult::success(vec![Content::text(format!(
                "not run: {}",
                args.0.command
            ))]))
        }
    }

    #[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
    struct ShellArgs {
        command: String,
    }

    #[tool_handler(router = self.tool_router)]
    impl rmcp::ServerHandler for StepServer {
        fn get_info(&self) -> rmcp::model::ServerInfo {
            rmcp::model::ServerInfo {
                capabilities: ServerCapabilities::builder().enable_tools().build(),
                ..Default::default()
            }
        }
    }

    fn call(id: &str, name: &str, arguments: serde_json::Value) -> Message {
        Message::assistant().with_tool_request(
            id,
            Ok(CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_string().into(),
                arguments: arguments.as_object().cloned(),
            }),
        )
    }

    struct Fixture {
        agent: Agent,
        session_id: String,
        runs: Arc<AtomicUsize>,
        _dirs: Vec<tempfile::TempDir>,
    }

    async fn fixture(todo: bool, provider: Arc<ScriptedProvider>) -> Fixture {
        let data = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let permissions = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let agent = Agent::with_config(
            AgentConfig::new(
                Arc::clone(&session_manager),
                Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
                None,
                BioRouterMode::Auto,
            )
            .with_project_hooks(false),
        );
        if todo {
            agent
                .add_extension(ExtensionConfig::Platform {
                    name: "todo".into(),
                    description: "todo".into(),
                    bundled: Some(true),
                    available_tools: vec![],
                })
                .await
                .expect("enable the Todo capability");
        }
        let runs = Arc::new(AtomicUsize::new(0));
        agent
            .extension_manager
            .add_inprocess_server("fixture", StepServer::new(Arc::clone(&runs)))
            .await
            .expect("inject the fixture tool");
        let session = session_manager
            .create_session(
                work.path().to_path_buf(),
                "planning gate".to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        agent
            .update_provider(provider, &session.id)
            .await
            .expect("bind the scripted provider");
        Fixture {
            agent,
            session_id: session.id,
            runs,
            _dirs: vec![data, work, permissions],
        }
    }

    /// Drive one user turn; return every message the stream yielded.
    async fn turn(fixture: &Fixture, prompt: &str) -> Vec<Message> {
        turn_declining(fixture, prompt).await.0
    }

    /// [`turn`], with a person who declines every card. Also returns how many
    /// cards there were.
    async fn turn_declining(fixture: &Fixture, prompt: &str) -> (Vec<Message>, usize) {
        let mut cards = 0;
        let stream = fixture
            .agent
            .reply(
                Message::user().with_text(prompt),
                SessionConfig {
                    id: fixture.session_id.clone(),
                    schedule_id: None,
                    max_turns: Some(20),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .expect("the turn starts");
        tokio::pin!(stream);
        let mut yielded = Vec::new();
        while let Some(event) = stream.next().await {
            if let AgentEvent::Message(message) = event.expect("the turn runs") {
                if let Some(card) = crate::pending_user_action::ephemeral_card_id(&message) {
                    cards += 1;
                    fixture
                        .agent
                        .handle_confirmation(
                            card.to_owned(),
                            PermissionConfirmation {
                                principal_type: PrincipalType::Tool,
                                permission: Permission::DenyOnce,
                            },
                        )
                        .await;
                }
                yielded.push(message);
            }
        }
        (yielded, cards)
    }

    fn notices(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|message| message.content.iter())
            .filter_map(|content| match content {
                MessageContent::SystemNotification(notice) => Some(notice.msg.clone()),
                _ => None,
            })
            .collect()
    }

    /// The notices the DURABLE transcript holds — what a reload, History and a
    /// shared session show, as opposed to what the live stream yielded.
    async fn persisted_notices(fixture: &Fixture) -> Vec<String> {
        let session = fixture
            .agent
            .config
            .session_manager
            .get_session(&fixture.session_id, true)
            .await
            .unwrap();
        notices(session.conversation.unwrap_or_default().messages())
    }

    async fn checklist(fixture: &Fixture) -> TodoState {
        let session = fixture
            .agent
            .config
            .session_manager
            .get_session(&fixture.session_id, false)
            .await
            .unwrap();
        TodoState::load(&session.extension_data).unwrap_or_default()
    }

    const FOUR_STEPS: &str =
        "1. create a temp dir 2. write hello.txt into it 3. count its bytes 4. delete it";

    #[tokio::test]
    async fn a_multi_step_turn_is_planned_redirected_worked_and_finished() {
        let provider = ScriptedProvider::new(vec![
            // 0: straight to work — refused once, pointed at the checklist.
            call("work-1", "fixture__step", serde_json::json!({"n": 1})),
            // 1: the plan.
            call(
                "plan",
                "todo__todo_write",
                serde_json::json!({"content": "- [ ] make the dir\n- [ ] write the file"}),
            ),
            // 2: the same work, which now runs.
            call("work-2", "fixture__step", serde_json::json!({"n": 1})),
            // 3: stops with the list open and nothing named — sent back.
            Message::assistant().with_text("All finished."),
            // 4: ticks the items, in one batch.
            call(
                "tick-1",
                "todo__todo_update",
                serde_json::json!({"id": "1", "status": "completed"}),
            )
            .with_tool_request(
                "tick-2",
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "todo__todo_update".into(),
                    arguments: Some(object!({"id": "2", "status": "completed"})),
                }),
            ),
            // 5: stops with every item completed.
            Message::assistant().with_text("Done: made the dir and wrote the file."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;

        let yielded = turn(&fixture, FOUR_STEPS).await;

        assert_eq!(
            provider.calls(),
            6,
            "exactly the scripted turn, no more and no less"
        );
        // The prompt states what the gate enforces, because the gate runs.
        assert!(provider
            .system_prompt(0)
            .contains("Biorouter enforces the checklist"));
        // 1. The reminder rode the first call's context…
        assert!(
            provider.shown(0).contains("Planning required"),
            "{}",
            provider.shown(0)
        );
        // 2. …the first work call was refused with a pointer to todo_write…
        let after_redirect = provider.shown(1);
        assert!(
            after_redirect.contains("Not run: this request has a list of 4 steps"),
            "{after_redirect}"
        );
        assert!(after_redirect.contains("todo__todo_write"));
        // …and never ran; the repeat after the plan did, exactly once.
        assert_eq!(fixture.runs.load(Ordering::SeqCst), 1);
        // The reminder is gone once the list exists.
        assert!(!provider.shown(2).contains("Planning required"));
        // 3. The early stop was sent back with the open items named.
        let after_block = provider.shown(4);
        assert!(
            after_block.contains("your checklist still has 2 unfinished item(s)"),
            "{after_block}"
        );
        // #1 is the current item without ever being marked so (derived).
        assert!(
            after_block.contains("#1 (in progress) make the dir"),
            "{after_block}"
        );
        assert!(after_block.contains("#2 (not started) write the file"));
        let shown_to_user = notices(&yielded);
        assert!(
            shown_to_user
                .iter()
                .any(|notice| notice.contains("📋") && notice.contains("#1, #2")),
            "{shown_to_user:?}"
        );
        // The list the chat summary reads: both items, both ticked.
        let state = checklist(&fixture).await;
        assert_eq!(state.items.len(), 2);
        assert!(state
            .items
            .iter()
            .all(|item| item.status == TodoStatus::Completed));
    }

    #[tokio::test]
    async fn a_one_line_turn_gets_no_reminder_no_redirect_and_no_list() {
        let provider = ScriptedProvider::new(vec![
            call("work", "fixture__step", serde_json::json!({"n": 1})),
            Message::assistant().with_text("Done."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;

        turn(&fixture, "Run the fixture step.").await;

        assert_eq!(provider.calls(), 2);
        assert!(!provider.shown(0).contains("Planning required"));
        assert!(!provider.shown(1).contains("Not run:"));
        assert_eq!(fixture.runs.load(Ordering::SeqCst), 1, "the call ran");
        assert!(checklist(&fixture).await.items.is_empty());
    }

    #[tokio::test]
    async fn with_the_todo_capability_off_the_plain_behaviour_returns() {
        let provider = ScriptedProvider::new(vec![
            call("work", "fixture__step", serde_json::json!({"n": 1})),
            Message::assistant().with_text("All finished."),
        ]);
        let fixture = fixture(false, Arc::clone(&provider)).await;

        turn(&fixture, FOUR_STEPS).await;

        assert_eq!(provider.calls(), 2);
        assert!(!provider.shown(0).contains("Planning required"));
        assert!(!provider
            .system_prompt(0)
            .contains("Biorouter enforces the checklist"));
        assert_eq!(fixture.runs.load(Ordering::SeqCst), 1, "not redirected");
    }

    /// The stop check's two ways out: naming the open items ends the turn at
    /// once, and a model that never does is let go after the cap — which does
    /// not reset between blocks, because every block here is followed by tool
    /// calls that would reset the Stop-hook counter.
    #[tokio::test]
    async fn the_stop_check_accepts_named_items_and_gives_up_at_the_cap() {
        let seed = call(
            "plan",
            "todo__todo_write",
            serde_json::json!({"content": "- [ ] one\n- [ ] two"}),
        );

        // Named: the open items are explained, so the first stop ends the turn.
        let provider = ScriptedProvider::new(vec![
            seed.clone(),
            Message::assistant().with_text("I stopped: #1 and #2 need your credentials."),
        ]);
        let named = fixture(true, Arc::clone(&provider)).await;
        let yielded = turn(&named, FOUR_STEPS).await;
        assert_eq!(provider.calls(), 2);
        assert!(notices(&yielded)
            .iter()
            .all(|notice| !notice.contains("📋")));

        // Stubborn: works, stops unnamed, works, stops unnamed, …
        let mut script = vec![seed];
        for n in 0..(crate::hooks::STOP_HOOK_BLOCK_CAP + 1) {
            script.push(call(
                &format!("work-{n}"),
                "fixture__step",
                serde_json::json!({"n": n}),
            ));
            script.push(Message::assistant().with_text("All finished."));
        }
        let provider = ScriptedProvider::new(script);
        let stubborn = fixture(true, Arc::clone(&provider)).await;
        let yielded = turn(&stubborn, FOUR_STEPS).await;
        let cap = crate::hooks::STOP_HOOK_BLOCK_CAP as usize;
        // The seed, then (work, stop) for each block, then the last (work,
        // stop) that the cap lets through.
        assert_eq!(provider.calls(), 1 + 2 * (cap + 1));
        let shown = notices(&yielded);
        assert_eq!(
            shown
                .iter()
                .filter(|notice| notice.contains("asking the agent to finish"))
                .count(),
            cap,
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|notice| notice.contains("finishing anyway")),
            "{shown:?}"
        );
    }

    /// **The stop check's notice survives a reload.**
    ///
    /// It is the gate's only visible output in practice — the live drive measured
    /// the redirect half never firing against real models (16 turns armed, 0
    /// redirected, across eight prompt shapes on two models) while the stop check
    /// does fire — so a notice that exists only in the live stream means a turn
    /// that was sent back to finish its checklist leaves no trace at all in
    /// History or after a reload.
    #[tokio::test]
    async fn the_stop_check_notices_are_in_the_durable_transcript() {
        let mut script = vec![call(
            "plan",
            "todo__todo_write",
            serde_json::json!({"content": "- [ ] one\n- [ ] two"}),
        )];
        // Stop unnamed until the cap lets the turn go, so BOTH notices are
        // produced in one run: the blocks, then the give-up.
        for n in 0..(crate::hooks::STOP_HOOK_BLOCK_CAP + 1) {
            script.push(call(
                &format!("work-{n}"),
                "fixture__step",
                serde_json::json!({"n": n}),
            ));
            script.push(Message::assistant().with_text("All finished."));
        }
        let fixture = fixture(true, ScriptedProvider::new(script)).await;

        let yielded = notices(&turn(&fixture, FOUR_STEPS).await);
        let stored = persisted_notices(&fixture).await;

        let planning = |notices: &[String]| -> Vec<String> {
            notices
                .iter()
                .filter(|notice| notice.contains("📋"))
                .cloned()
                .collect()
        };
        assert!(
            !planning(&yielded).is_empty(),
            "the run must produce the notices in the first place: {yielded:?}"
        );
        assert_eq!(
            planning(&stored),
            planning(&yielded),
            "every 📋 notice the stream showed must also be in the stored transcript"
        );
        assert!(
            planning(&stored)
                .iter()
                .any(|notice| notice.contains("asking the agent to finish")),
            "{stored:?}"
        );
        assert!(
            planning(&stored)
                .iter()
                .any(|notice| notice.contains("finishing anyway")),
            "{stored:?}"
        );
    }

    fn plan_of_two() -> Message {
        call(
            "plan",
            "todo__todo_write",
            serde_json::json!({"content": "- [ ] one\n- [ ] two"}),
        )
    }

    /// A call that asks a person even in Auto mode.
    fn asking_call(id: &str) -> Message {
        call(
            id,
            "fixture__shell",
            serde_json::json!({"command": "echo x > /etc/biorouter-planning-probe"}),
        )
    }

    /// The checklist notices of a turn, and how often the model was asked.
    async fn declined_turn(script: Vec<Message>) -> (usize, usize, Vec<String>, TodoState) {
        let provider = ScriptedProvider::new(script);
        let fixture = fixture(true, Arc::clone(&provider)).await;
        let (yielded, cards) = turn_declining(&fixture, FOUR_STEPS).await;
        let notices = notices(&yielded)
            .into_iter()
            .filter(|notice| notice.contains("📋"))
            .collect();
        (provider.calls(), cards, notices, checklist(&fixture).await)
    }

    /// TURN-6 / S7. A person said no and the agent said so: that is the end of
    /// the turn. The list keeps its open items for the next one.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    #[serial_test::serial]
    async fn a_reply_after_a_persons_decline_ends_the_turn() {
        let (calls, cards, notices, list) = declined_turn(vec![
            plan_of_two(),
            asking_call("ask"),
            Message::assistant().with_text("I stopped there, because you declined that write."),
        ])
        .await;
        assert_eq!(cards, 1);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(calls, 3, "no extra request after the closing reply");
        assert!(list
            .items
            .iter()
            .all(|item| item.status == TodoStatus::Pending));

        // A call beside the declined one in the same step may answer after it.
        let mut batch = asking_call("ask");
        batch
            .content
            .extend(call("beside", "fixture__step", serde_json::json!({"n": 1})).content);
        let (calls, cards, notices, _) = declined_turn(vec![
            plan_of_two(),
            batch,
            Message::assistant().with_text("I stopped there, because you declined that write."),
        ])
        .await;
        assert_eq!(cards, 1);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(calls, 3);
    }

    /// Work after the decline puts the turn back under the check.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    #[serial_test::serial]
    async fn a_decline_does_not_excuse_the_work_that_follows_it() {
        let provider = ScriptedProvider::new(vec![
            plan_of_two(),
            asking_call("ask"),
            call("more", "fixture__step", serde_json::json!({"n": 1})),
            Message::assistant().with_text("All finished."),
            Message::assistant().with_text("#1 and #2 wait for you."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;
        let (yielded, cards) = turn_declining(&fixture, FOUR_STEPS).await;
        assert_eq!(cards, 1);
        let reminders = notices(&yielded)
            .into_iter()
            .filter(|notice| notice.contains("📋"))
            .count();
        assert_eq!(reminders, 1);
        assert_eq!(provider.calls(), 5);
        // The reminder asks for the open items, never for the declined work.
        let shown = provider.shown(4);
        assert!(
            shown.contains("The user declined an operation in this turn"),
            "{shown}"
        );
        assert!(!shown.contains("Finish the work"), "{shown}");
    }

    /// A decline counts until the person writes again. What Biorouter itself says
    /// to the model in between does not end it.
    #[test]
    fn a_decline_counts_until_the_person_writes_again() {
        let person = crate::agents::tool_execution::person_declined_response(
            "fixture__step",
            None,
            "a",
            &[],
        );
        let mut conversation = answered("a", &person, "Going on.");
        for message in answered("b", "done", "Finished.").messages() {
            conversation.push(message.clone());
        }
        assert!(declined_since_the_person_wrote(&conversation));
        conversation.push(Message::user().with_text("Before you finish").agent_only());
        assert!(declined_since_the_person_wrote(&conversation));
        conversation.push(Message::user().with_text("Now do the rest."));
        assert!(!declined_since_the_person_wrote(&conversation));
        assert!(!declined_since_the_person_wrote(&answered(
            "a",
            crate::agents::tool_execution::UNATTENDED_APPROVAL_RESPONSE,
            "Stopped."
        )));
    }

    /// Keeping the list is not work: a model that marks where it stopped and then
    /// says so has still stopped at the decline.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    #[serial_test::serial]
    async fn keeping_the_list_after_a_decline_is_not_more_work() {
        let (calls, cards, notices, _) = declined_turn(vec![
            plan_of_two(),
            asking_call("ask"),
            call(
                "keep",
                "todo__todo_update",
                serde_json::json!({"updates": [{"id": "1", "status": "in_progress"}]}),
            ),
            Message::assistant().with_text("I stopped there, because you declined that write."),
        ])
        .await;
        assert_eq!(cards, 1);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(calls, 4);
    }

    /// One answered call and the reply after it, as the loop stores them.
    fn answered(id: &str, answer: &str, reply: &str) -> Conversation {
        Conversation::new_unvalidated(vec![
            call(id, "fixture__step", serde_json::json!({"n": 1})),
            Message::user()
                .with_tool_response(id, Ok(CallToolResult::error(vec![Content::text(answer)]))),
            Message::assistant().with_text(reply),
        ])
    }

    /// Only a person's own no counts. A hook, a standing rule and a run with
    /// nobody to ask are the harness talking, and the model still has work to do.
    #[test]
    fn only_a_persons_own_decline_counts() {
        use crate::agents::tool_execution::{
            person_declined_response, DECLINED_RESPONSE, UNATTENDED_APPROVAL_RESPONSE,
        };
        let step = std::collections::HashSet::from(["a".to_string()]);
        let person = person_declined_response("fixture__step", None, "a", &[]);
        assert!(a_person_declined(
            &answered("a", &person, "Stopped."),
            &step
        ));
        // What Biorouter itself puts before the sentence: the header of a failed call,
        // and the tool whose error ended a script.
        let header = "[tool_error kind=permission_denied retryable=false] Do not retry.";
        for person in [
            format!("{header}\n{person}"),
            format!("Error: Module error: Error: Tool error from fixture__shell: {person}"),
            format!(
                "{header}\nError: Module error: Error: Tool error from fixture__shell: {person}"
            ),
        ] {
            let answer = answered("a", &person, "Stopped.");
            assert!(a_person_declined(&answer, &step), "{person}");
            assert!(declined_since_the_person_wrote(&answer), "{person}");
        }
        for other in [
            DECLINED_RESPONSE.to_string(),
            format!("{DECLINED_RESPONSE}\n\nHook feedback: not now"),
            UNATTENDED_APPROVAL_RESPONSE.to_string(),
            // An error that quotes the sentence.
            format!("{DECLINED_RESPONSE}\n\nHook feedback: {person}"),
            format!("grep: 1: {person}"),
            format!("{header}\nThe log says: {person}"),
            format!("Error: Module error: Error: Tool error from fixture__shell: exit 1: {person}"),
        ] {
            let answer = answered("a", &other, "Stopped.");
            assert!(!a_person_declined(&answer, &step), "{other}");
            assert!(!declined_since_the_person_wrote(&answer), "{other}");
        }
        // A call that worked, whatever its text is.
        let mut read = Conversation::new_unvalidated(vec![call(
            "a",
            "fixture__step",
            serde_json::json!({"n": 1}),
        )]);
        read.push(Message::user().with_tool_response(
            "a",
            Ok(CallToolResult::success(vec![Content::text(&person)])),
        ));
        read.push(Message::assistant().with_text("Stopped."));
        assert!(!a_person_declined(&read, &step));
        assert!(!declined_since_the_person_wrote(&read));
        assert!(!a_person_declined(
            &answered("b", &person, "Stopped."),
            &step
        ));
        // The same id again, for a later call that ran.
        let mut later = answered("a", &person, "Going on.");
        for message in answered("a", "done", "Finished.").messages() {
            later.push(message.clone());
        }
        assert!(!a_person_declined(&later, &step));
    }

    /// Start a turn, let it store its checklist, and stop it the way a surface does: the
    /// token trips, the stream is dropped, and the agent settles what is left.
    async fn turn_stopped_once_it_has_a_list(fixture: &Fixture, prompt: &str) {
        let cancel = tokio_util::sync::CancellationToken::new();
        {
            let stream = fixture
                .agent
                .reply(
                    Message::user().with_text(prompt),
                    SessionConfig {
                        id: fixture.session_id.clone(),
                        schedule_id: None,
                        max_turns: Some(20),
                        max_tool_calls: None,
                        budget: None,
                        retry_config: None,
                        reasoning_effort: None,
                    },
                    Some(cancel.clone()),
                )
                .await
                .expect("the turn starts");
            tokio::pin!(stream);
            while checklist(fixture).await.items.is_empty() {
                let event = stream.next().await.expect("the turn is still running");
                event.expect("the turn runs");
            }
            cancel.cancel();
        }
        fixture
            .agent
            .settle_interrupted_turn(&fixture.session_id, &[], true)
            .await
            .expect("the stopped turn settles");
    }

    /// The person stopped a turn that had a list. In the turns after it they only have
    /// items marked, and the check must not send the model back to the stopped work.
    async fn mark_two_items_after_a_stop(command: Option<&str>) {
        let tick = |id: &str| {
            let update = serde_json::json!({"id": id, "status": "completed"});
            call(&format!("tick-{id}"), "todo__todo_update", update)
        };
        let provider = ScriptedProvider::new(vec![
            // The turn that is stopped.
            call(
                "plan",
                "todo__todo_write",
                serde_json::json!({"content": "- [ ] one\n- [ ] two\n- [ ] three"}),
            ),
            // The next one: 1 to 3.
            tick("1"),
            Message::assistant().with_text("Marked."),
            Message::assistant().with_text("#2 and #3 are open, because you stopped them."),
            // And the one after that: 4 to 6.
            tick("2"),
            Message::assistant().with_text("Marked."),
            Message::assistant().with_text("#3 is still open."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;
        turn_stopped_once_it_has_a_list(&fixture, FOUR_STEPS).await;
        if let Some(command) = command {
            turn(&fixture, command).await;
        }
        assert_eq!(provider.calls(), 1, "stopped before its second request");

        for (prompt, reminded, open) in [
            (
                "I did the first one myself. Mark it.",
                3,
                "left #2, #3 open",
            ),
            ("The second one too.", 6, "left #3 open"),
        ] {
            turn(&fixture, prompt).await;
            assert_eq!(provider.calls(), reminded + 1);
            let shown = provider.shown(reminded);
            let asked = shown
                .rsplit("Before you finish: ")
                .next()
                .expect("the last reminder");
            assert!(asked.contains(open), "{command:?}: {asked}");
            assert!(!asked.contains("Finish"), "{command:?}: {asked}");
        }
        assert_eq!(fixture.runs.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn after_a_stopped_turn_its_open_items_are_named_and_not_ordered() {
        mark_two_items_after_a_stop(None).await;
    }

    /// A command that Biorouter answers itself is no turn, also when it takes the note of
    /// the stop out of the chat.
    #[tokio::test]
    async fn a_command_after_a_stop_does_not_bring_the_stopped_work_back() {
        for command in ["/effort", "/clear"] {
            mark_two_items_after_a_stop(Some(command)).await;
        }
    }

    /// A turn that ended on an error counts like a stopped one.
    #[tokio::test]
    async fn the_items_a_failed_turn_left_open_are_named_and_not_ordered() {
        let provider = ScriptedProvider::new(vec![
            call(
                "plan",
                "todo__todo_write",
                serde_json::json!({"content": "- [ ] one\n- [ ] two"}),
            ),
            Message::assistant().with_text(REQUEST_FAILS),
            // The next turn: 2 to 4.
            call(
                "tick",
                "todo__todo_update",
                serde_json::json!({"id": "1", "status": "completed"}),
            ),
            Message::assistant().with_text("Marked."),
            Message::assistant().with_text("#2 is still open."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;
        turn(&fixture, FOUR_STEPS).await;
        assert_eq!(provider.calls(), 2, "the failed request ended the turn");

        turn(&fixture, "I did the first one myself. Mark it.").await;
        assert_eq!(provider.calls(), 5);
        let shown = provider.shown(4);
        let asked = shown
            .rsplit("Before you finish: ")
            .next()
            .expect("the last reminder");
        assert!(asked.contains("left #2 open"), "{asked}");
        assert!(!asked.contains("Finish"), "{asked}");
    }

    /// A person who pressed Stop is not asked to have the work finished, and neither
    /// is one who declined a call, once the reply says something about it.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_stopped_turn_gets_no_checklist_reminder() {
        let provider = ScriptedProvider::new(vec![
            plan_of_two(),
            Message::assistant().with_text("#1 and #2 wait for you."),
        ]);
        let fixture = fixture(true, Arc::clone(&provider)).await;
        turn(&fixture, FOUR_STEPS).await;
        let cut_short = Conversation::new_unvalidated(vec![
            Message::user().with_text(FOUR_STEPS),
            Message::assistant().with_text("I was about to"),
        ]);
        let stop = |stopped| {
            fixture
                .agent
                .checklist_stop(&fixture.session_id, &cut_short, stopped)
        };
        assert!(matches!(stop(false).await, ChecklistStop::Block { .. }));
        assert!(matches!(stop(true).await, ChecklistStop::Clear));

        let declined = crate::agents::tool_execution::person_declined_response(
            "fixture__step",
            None,
            "ask",
            &[],
        );
        let asked = [asking_call("ask")
            .content
            .iter()
            .find_map(|content| content.as_tool_request().cloned())
            .expect("a tool request")];
        fixture
            .agent
            .planning
            .note_step(&fixture.session_id, &asked);
        for (reply, may_end) in [("I stopped there.", true), ("  ", false)] {
            let conversation = answered("ask", &declined, reply);
            let stop = fixture
                .agent
                .checklist_stop(&fixture.session_id, &conversation, false)
                .await;
            assert_eq!(matches!(stop, ChecklistStop::Clear), may_end, "{reply:?}");
        }
    }
}
