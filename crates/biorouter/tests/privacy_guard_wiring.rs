//! **The wiring census** (issue #56): every privacy guard in the registry below
//! has at least one live production caller, or a row saying why it has none.
//!
//! # Why this file exists
//!
//! Five times in this campaign the same defect shipped: *a guard written,
//! correct, unit-tested — and never called.* The worst instance was
//! [`privacy::visibility::may_read`] and [`privacy::visibility::appears_in_list`]
//! having **zero** callers while `workspace_read_conversation` checked
//! `session_type == Hidden` and nothing else, so a public chat read private
//! transcripts, listed private chats, and injected prompts into them. Every unit
//! test in the tree passed the whole time, because the unit under test was
//! correct. Code review passes it too, for the same reason: the function you are
//! reading is right.
//!
//! An audit finds today's instances. This finds every future one.
//!
//! # What it asserts, exactly
//!
//! For each [`Guard`] in [`REGISTRY`], the census walks `crates/**/src/**.rs`,
//! removes comments, string bodies and `#[cfg(test)]` items, and measures the
//! **exact** set of places the guard's identifier occurs, split by kind (a call,
//! a bare reference, an import). That measured map must equal the declared
//! [`Site`] rows. Then, by [`Status`]:
//!
//! * [`Status::Wired`] — at least one real call or reference **outside the
//!   defining file**. This is the assertion that fails when a guard is
//!   disconnected.
//! * [`Status::WiredThrough`] — no outside caller, but reached from a named
//!   guard inside its own file, which must itself be wired. The chain is
//!   checked, so a "helper of a wired guard" cannot quietly become a helper of a
//!   dead one.
//! * [`Status::Unwired`] — no live caller at all, deliberately or as an admitted
//!   gap, with the reason written down. The audit asserts it really has none: if
//!   someone wires it, this test fails and the row has to move. A gap that gets
//!   closed should not stay filed as a gap.
//!
//! # Three things it does NOT do, each learned from a gate that passed by accident
//!
//! ⚠ **It does not grep for a name.** This campaign shipped a grep gate that
//! passed on a mention in a comment. Comments and string literals are removed by
//! a small lexer before anything is counted, and every site is classified as a
//! call, a reference or an import — an `use` line is not wiring.
//!
//! ⚠ **It does not trust a name match to be the guard.** `may_read` is also a
//! method on the memory server's `Audience`, and `privacy_refusal` is also a
//! local variable in the agent loop. Those are declared as
//! [`SiteKind::Unrelated`] rows and excluded from every wiring decision — so a
//! guard cannot look wired because something else shares its name. That is the
//! difference between counting call sites and counting matches.
//!
//! ⚠ **It does not assume the walk worked.** A broken walk reports the same
//! empty set as a clean tree. The controls below assert the file count, assert
//! that spellings only tests use are absent from what the census calls
//! production (so the split is real in one direction), and assert that every
//! guard the census calls unwired is nonetheless mentioned in the tree's *test*
//! text (so the split is real in the other, and "no production caller" is not
//! "no file was read").
//!
//! # The residual, stated rather than left to be discovered
//!
//! The completeness half ([`REGISTRY_COVERS_EVERY_GUARD_MODULE`]) discovers new
//! `pub fn`s only in [`COMPLETE_MODULES`] — the three files whose every public
//! function is a reach decision. A new predicate added to `privacy/refusal.rs`,
//! `privacy/mixing.rs` or `knowledge/tier.rs` is **not** discovered; those files
//! contribute curated rows only. Widening completeness to them means classifying
//! their accessors too, and a census padded with `as_sql` and `is_private` rows
//! is one people stop reading. If a new reach predicate lands outside the three,
//! add its row by hand.
//!
//! [`privacy::visibility::may_read`]: biorouter::privacy::visibility::may_read
//! [`privacy::visibility::appears_in_list`]: biorouter::privacy::visibility::appears_in_list
//! [`REGISTRY_COVERS_EVERY_GUARD_MODULE`]: the_registry_covers_every_guard_module

biorouter::sandbox_this_test_binary!();

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

// ---------------------------------------------------------------------------
// The registry.
// ---------------------------------------------------------------------------

/// How a site mentions the guard, as the scanner classifies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Counts {
    /// `ident(` — a call.
    calls: usize,
    /// The bare identifier in a code position: a function passed as a value
    /// (axum middleware), a module path that happens to share the name, a local
    /// binding that happens to share the name.
    refs: usize,
    /// Inside a `use` statement. An import is not wiring: a guard can be
    /// imported, re-exported and never called.
    imports: usize,
}

const fn c(calls: usize, refs: usize, imports: usize) -> Counts {
    Counts {
        calls,
        refs,
        imports,
    }
}

/// Whether a site is the guard at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiteKind {
    /// This site really is the guard: a call, or a deliberate reference to it.
    Guard,
    /// Something else with the same name. Recorded so the map stays exact, and
    /// excluded from every wiring decision.
    Unrelated,
}

/// One file that mentions a guard, and what those mentions are.
struct Site {
    file: &'static str,
    counts: Counts,
    kind: SiteKind,
    /// What is at this site. Not decoration: a census whose rows are bare paths
    /// is one a future engineer extends by pasting a line to make the build
    /// green.
    what: &'static str,
}

enum Status {
    /// Has live production callers outside its defining file.
    Wired,
    /// Reached only from inside its own file, by the named guard — which must
    /// itself be wired, and is checked to be.
    WiredThrough(&'static str),
    /// Has no live production caller. The string says why, and who owns the
    /// decision to leave it that way.
    Unwired(&'static str),
}

struct Guard {
    ident: &'static str,
    defined_in: &'static str,
    /// What this predicate decides. A guard nobody can describe is a guard
    /// nobody can tell is missing.
    decides: &'static str,
    status: Status,
    sites: &'static [Site],
}

/// Files whose every production `pub fn` must appear in [`REGISTRY`]. See the
/// module doc's residual for why the list is three files and not the whole of
/// `privacy/`.
const COMPLETE_MODULES: &[&str] = &[
    "crates/biorouter/src/privacy/visibility.rs",
    "crates/biorouter-server/src/routes/session_reach.rs",
    "crates/biorouter/src/privacy/extensions.rs",
];

const VISIBILITY: &str = "crates/biorouter/src/privacy/visibility.rs";
const SESSION_REACH: &str = "crates/biorouter-server/src/routes/session_reach.rs";
const EXTENSIONS: &str = "crates/biorouter/src/privacy/extensions.rs";

/// Every privacy guard under census, as measured against this tree.
const REGISTRY: &[Guard] = &[
    // ------------------------------------------------------------ §7, the
    // capability matrix. One predicate per verb.
    Guard {
        ident: "may_read",
        defined_in: VISIBILITY,
        decides: "READ ⇔ VIS: whether a caller of tier C may read a session classified T",
        // It was `WiredThrough("refuse_unless_readable")` until `biorouter web` became
        // its first caller outside this file; the in-file row below still holds.
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/commands/session_decisions.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`check_local_reach`, the gate on `biorouter session decisions` and \
                       `biorouter session monitors` when they read the LOCAL store (no daemon \
                       answered): a chat's decision log holds what each call was sent, its own \
                       content, so the chat must be readable at this terminal's capability, as \
                       `routes::decisions` requires over HTTP. Plus its import",
            },
            Site {
                file: "crates/biorouter-cli/src/commands/session_subagents.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`biorouter session subagents` read from the LOCAL store (no daemon \
                       answered): the parent chat must be readable at this terminal's \
                       capability, as `GET /sessions/{id}/subagents` requires over HTTP, so \
                       unsetting the daemon secret is not a way around the route's gate. Plus \
                       its import",
            },
            Site {
                file: "crates/biorouter-cli/src/commands/web.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`refuse_turn_unless_reachable`, the gate on `biorouter web`'s WebSocket: \
                       a message there runs a turn in whichever chat it names, so the page must \
                       be able to read that chat. Plus its import",
            },
            Site {
                file: "crates/biorouter-mcp/src/memory/mod.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Unrelated,
                what: "`Audience::may_read` on the memory server, an unrelated method that \
                       happens to share the name. Left in the map on purpose: it is the \
                       standing proof that a name match is not a call site, because these \
                       two hits alone would satisfy a census that only counted matches",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`handle_read_conversation`, on the row that was loaded with the \
                       transcript: `refuse_unless_visible` read the row before that load, and a \
                       turn can mark the chat private in between",
            },
            Site {
                file: VISIBILITY,
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`refuse_unless_readable`'s two asks: the short-circuit for a caller \
                       that may read Private at all, and the decision on the resolved row",
            },
        ],
    },
    Guard {
        ident: "appears_in_list",
        defined_in: VISIBILITY,
        decides: "whether a session may appear in a listing at all: omission, not redaction, \
                  because an LLM-generated title is content",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/commands/session_subagents.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`biorouter session subagents` on the local store: each child is listed \
                       at this terminal's capability before the phase plan is rebuilt from the \
                       children that remain, the CLI counterpart of the route's `lists_session` \
                       filter. Plus its import",
            },
            Site {
                file: "crates/biorouter-server/src/routes/crew_tools/mod.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`Ctx::lists_chat`, the one filter every Crew person-tool action that \
                       names another chat asks before it does (account ownership AO-12): \
                       `crew__read grants_list` and `crew__change grants_revoke` name chats \
                       holding a grant, and `crew__read tasks_list` and `tasks_watch` show a \
                       task whose conversation is a chat of its own. A model's call, not an HTTP \
                       caller, so it is `workspace_list`'s rule on the call's one sampled \
                       capability rather than `lists_session`, which needs the person's proof. \
                       Plus its import",
            },
            Site {
                file: "crates/biorouter/src/agents/schedule_tool.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`platform__manage_schedule`'s `sessions` action, which lists a job's \
                       execution sessions by name and working directory",
            },
            Site {
                file: "crates/biorouter/src/agents/recurring.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`/schedule sessions <id>`, the same listing typed as a slash command: a \
                       run of a schedule whose work is private is a private chat, so a chat \
                       that is not on a private model is shown only the runs it could list — \
                       filtered, as `GET /schedule/{id}/sessions` filters, on the command's \
                       one sampled capability",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`workspace_list`, where the filter sits BEFORE the match counter so \
                       the paging metadata cannot become a count oracle",
            },
        ],
    },
    Guard {
        ident: "refuse_unless_readable",
        defined_in: VISIBILITY,
        decides: "READ applied to a session the caller merely NAMED: resolve the target's \
                  classification metadata-only, then ask `may_read`",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/figure_source.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`FigureCall::find`, which hands a chat's own stored figure to a call that \
                       names it by id. A turn of a private chat runs at a private capability, but \
                       `POST /agent/call_tool` dispatches at `public_enforced()` for any chat the \
                       daemon secret names, so without this ask a secret-only caller could have a \
                       private chat's figure drawn again and read it back. A refusal is answered \
                       as a figure that is not there. Plus its import",
            },
            Site {
                file: "crates/biorouter/src/agents/schedule_tool.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`platform__manage_schedule`'s `session_content` action, which returns \
                       a named session's entire transcript; and, from 2026-12-22, \
                       `Agent::may_tell_last_run`, asked of each chat the record of a \
                       schedule's last run names before `list` shows that record to a chat that \
                       is not on a private model",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`WorkspaceClient::refuse_unless_visible`, shared by the read handlers \
                       and the writable-lineage adapter",
            },
        ],
    },
    Guard {
        ident: "may_write",
        defined_in: VISIBILITY,
        decides: "WRITE ⇔ VIS: whether a caller may steer a session, which is now every \
                  session it may read. The lineage clause it used to carry — steer what you \
                  spawned, read everything else — is retired: an agent may inject into any \
                  conversation, and the tier is the only boundary",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/commands/web.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`refuse_turn_unless_reachable`, the write half: a `biorouter web` message \
                       is written into the chat it names. Plus its import",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "the shared writable adapter used by send_prompt, set_tools and close",
            },
        ],
    },
    Guard {
        ident: "next_turn_is_public",
        defined_in: "crates/biorouter/src/privacy/next_turn.rs",
        decides: "whether a chat's next turn runs with public capability, asked beside \
                  `may_write` for a caller that can reach only public work: the stored mark is \
                  raised by a private model's first turn, not when that model is chosen",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/workspace/services.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`refuse_a_private_turn`, asked by `start_detached_turn` with the turn \
                       lock held, before and after the chat's model is restored, whatever the \
                       caller checked first. Plus its import",
            },
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`new_turn_reach`, asked by `POST /reply` of a new turn before anything is \
                       written. Plus its import",
            },
            Site {
                file: "crates/biorouter/src/agents/code_execution_extension/watch.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`LiveHost::may_wake`, asked before a finished job or a job watch steers, \
                       starts a turn in or adds a note to its own chat, on the tier the work \
                       was started on",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`refuse_unless_writable`, the one write gate of send_prompt (every \
                       mode), set_tools, close and monitor",
            },
        ],
    },
    Guard {
        ident: "requires_first_crossing_approval",
        defined_in: VISIBILITY,
        decides: "whether a write is a downgrade crossing (private caller → public target) and \
                  so must disclose its payload the first time",
        // ⚠ This row read `Status::Unwired("OPERATOR DECISION OUTSTANDING")` for a long
        // time, and what settled the decision was widening the write rule. While WRITE
        // carried its lineage clause, the only public targets a private caller could write
        // into were ones it had spawned itself; now it can write into any public
        // conversation on the machine, so the moment private-origin text leaves for a
        // public model is one the user has to be able to see. The state the predicate
        // always needed is `privacy/crossing.rs`.
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/privacy/crossing.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`needs_disclosure`, which crosses the pure predicate with the \
                       (caller, target) ledger the disclosure is keyed on. The inspector \
                       that raises the approval — `WorkspaceCrossingInspector` — asks \
                       through here rather than asking the predicate itself, so there is \
                       one place that knows what 'first' means",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`record_crossing_if_disclosed`, the RECORD half, called by both \
                       `handle_send_prompt` and `handle_set_tools`. ONE call site for two \
                       handlers, deliberately: the pair is marked as crossed only once the \
                       write has landed AND only when there was something to disclose, and \
                       a second copy of that pair of conditions is how one of them goes \
                       missing",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_inspector.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "the one crossing whose target does not exist yet. \
                       `workspace_open { new: { prompt } }` mints its conversation and \
                       writes into it in a single call, so there is no row for \
                       `needs_disclosure` to consult and no ledger entry that could make \
                       it a SECOND crossing — a call that creates its own target is a \
                       first crossing outright. It therefore asks the pure predicate \
                       directly, against `Public`, which is the classification a new \
                       conversation is born at. \
                       ⚠ This site was ABSENT while the tool was not, which is exactly \
                       the hole the census exists to make visible from the other \
                       direction: a private chat could write caller-chosen text into a \
                       new public conversation with no card and no ledger entry, while \
                       `workspace_send_prompt` with the same text into the same session \
                       raised one",
            },
        ],
    },
    Guard {
        ident: "has_no_model",
        defined_in: "crates/biorouter/src/privacy/next_turn.rs",
        decides: "whether a chat has no model at all, so a turn there can only say that no \
                  provider is set. It lets a caller past `next_turn_is_public`, and only where \
                  the turn then runs under `public_only`, which Gate B holds",
        status: Status::Wired,
        sites: &[Site {
            file: SESSION_REACH,
            counts: c(1, 0, 1),
            kind: SiteKind::Guard,
            what: "`new_turn_reach`, whose `Ok(true)` is the public-only limit. Plus its import",
        }],
    },
    // ------------------------------------------------------- the HTTP reach
    // gate. `session_id` is a request parameter, not a credential.
    Guard {
        ident: "new_turn_reach",
        defined_in: SESSION_REACH,
        decides: "whether an HTTP caller may start a new turn in a chat it reaches: a chat not \
                  marked private whose next turn runs on a private model takes what a private \
                  chat takes",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/reply.rs",
            counts: c(1, 0, 0),
            kind: SiteKind::Guard,
            what: "`POST /reply`, for a request that names no turn the daemon knows",
        }],
    },
    Guard {
        ident: "session_reach",
        defined_in: SESSION_REACH,
        decides: "whether an HTTP caller naming a session may reach it: private and unreadable \
                  targets require the user-action proof",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/compaction.rs",
                counts: c(2, 0, 2),
                kind: SiteKind::Guard,
                what: "Check reach before looking up the chat identity and again before the bound snapshot.",
            },
            Site {
                file: SERVER_SETTINGS_RECORDS,
                counts: c(0, 6, 1),
                kind: SiteKind::Unrelated,
                what: "the MODULE: its `use` and the qualifier on the six \
                       `session_reach::settings_caller` calls of the dictionary's and the \
                       history's settings stores (S3 Part B). A settings change names no chat \
                       to reach, so the stores never call this function",
            },
            // ⚠ The `refs` on these four rows are the MODULE qualifier: the gate
            // is called as `session_reach::session_reach(…)`, which is one
            // reference to the module and one call to the function on the same
            // line. Counted honestly rather than folded into the call, so that a
            // handler which imported the module and never called the gate would
            // read as refs-only and stand out.
            Site {
                file: "crates/biorouter-server/src/routes/apps.rs",
                counts: c(0, 3, 0),
                kind: SiteKind::Unrelated,
                what: "the MODULE qualifier on `session_reach::HttpCaller` (twice) and \
                       `http_caller`, for `POST /apps/{id}/export`: a full export asks \
                       `reach_knowledge_base` of each base it would carry, and names no chat, so \
                       it never calls this function",
            },
            Site {
                file: "crates/biorouter-server/src/routes/active_work.rs",
                counts: c(0, 3, 0),
                kind: SiteKind::Unrelated,
                what: "the MODULE qualifier on `session_reach::HttpCaller`, `http_caller` and \
                       `work_reach`. `GET /active_work` filters through `lists_work` and its \
                       cancel asks `work_reach`, which calls this function for the work's chat; \
                       neither route calls it directly, which is what refs-only records here",
            },
            Site {
                file: "crates/biorouter-server/src/routes/action_required.rs",
                counts: c(4, 4, 0),
                kind: SiteKind::Guard,
                what: "four direct reach checks: the folder decision in \
                       `POST /action-required/tool-confirmation` before resolving the pending \
                       request, the non-folder `allow_session` decision in the same route before \
                       looking up the named chat's live agent, `POST /action-required/crew-step` \
                       before reading the registry so an out-of-reach caller cannot learn whether \
                       the chat exists from a missing card, and \
                       `POST /action-required/model-step/dismiss` (models page design PR 5) on \
                       the same rule before it looks for the install or sign-in card. Each call \
                       also names the module once",
            },
            Site {
                file: "crates/biorouter-server/src/routes/folder_access.rs",
                counts: c(2, 2, 0),
                kind: SiteKind::Guard,
                what: "`GET /action-required/folder-access` before listing the named chat's \
                       grants, and `POST /action-required/folder-access/revoke` before changing \
                       one. Each call also names the module once. Native lifetime scoping adds \
                       owner isolation after these existing reach decisions; it does not replace them",
            },
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(7, 15, 0),
                kind: SiteKind::Guard,
                what: "Eight additional module qualifiers name incarnation checks and the refusal. \
                       For background tool jobs, this route names the request binding parser \
                       and two incarnation confirmations. Job admission reaches the existing \
                       `authorize_agent_control` gate, so it adds no direct reach call. \
                       `POST /agent/resume`, `POST /agent/update_from_session`, and `POST \
                       /agent/update_working_dir`, plus the shared `authorize_agent_control` \
                       gate used by provider, extension, stop, and restart mutations — and, \
                       since QA's 2026-09-10 M2, `GET /agent/tools` (a private chat's \
                       private-extension tool names, handed to a secret-only caller while \
                       `add_extension` on the same chat refused) and `GET \
                       /agent/callable_tool_count`, both of which mint an agent for the chat \
                       they name. \
                       ⚠ The count went 4 → 7. The first two additions were routes that had no \
                       gate at all rather than second gates on guarded ones: `/agent/tools` \
                       answered any caller that could name a chat, and the SD-8 review of #260 \
                       found `callable_tool_count` doing the same through `get_or_create_agent`, \
                       which CREATES an agent for a session that has none — so each fix is the \
                       same reach gate, placed before the fetch for the reason \
                       `agent_add_extension` states at its own. \
                       `POST /agent/call_tool` also asks this gate before authorizing a \
                       Crew-scoped tool call, so a private session cannot be used to discover \
                       or invoke its bound tool. \
                       On a daemon that holds no user-action key `authorize_agent_control` is \
                       also the turn-control gate of `/agent/cancel` and the two continuation \
                       routes (SD-11), reached from `routes::reply`'s `authorize_turn_control` \
                       by name — so SD-11 added no call here. `/interrupt` keeps the proof on \
                       every daemon and reaches neither gate",
            },
            Site {
                file: "crates/biorouter-server/src/routes/crew.rs",
                counts: c(1, 1, 0),
                kind: SiteKind::Guard,
                what: "`POST /crew/connections/{id}/sessions/{session_id}/grant` (`grant_session`), \
                       which requires human proof and checks session reach before attaching \
                       conversation authority to the Crew connection",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(1, 4, 1),
                kind: SiteKind::Guard,
                what: "The gate before a stream reads the chat tier, live model and recording identity. \
                       The four module qualifiers name this gate and three calls to `http_caller`.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(1, 10, 1),
                kind: SiteKind::Guard,
                what: "Open Chat gates the linked session before reading its transcript. The other \
                       nine module qualifiers name eight `http_caller` calls and the history \
                       entry gate.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(1, 18, 1),
                kind: SiteKind::Guard,
                what: "The ordinary dictionary routes gate access before reading an origin chat \
                       for a term or an observation. The module qualifiers are that call, \
                       `gate_dictionary_entry` and sixteen `http_caller` calls.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/knowledge.rs",
                counts: c(1, 7, 0),
                kind: SiteKind::Guard,
                what: "`POST /knowledge/bases/{id}/ingest-conversation`, one call inside the \
                       loop over the chats the request names, before any transcript is read: \
                       the route streams what a model makes of those chats back to its caller, \
                       and a caller holding only the daemon secret could name a private model \
                       (QA 2026-09-10 H2). The other seven refs are the MODULE qualifier on \
                       `session_reach::gate_knowledge_base`, `http_caller` (FOUR handlers \
                       since the adversarial review of 2026-09-12 gated `POST \
                       /knowledge/bases`) and `HttpCaller` — names that live beside the gate, \
                       not the gate. `calls` is unmoved: the create gate asks \
                       `mints_knowledge_base`, its own row below, not this function",
            },
            Site {
                file: "crates/biorouter-server/src/routes/mod.rs",
                counts: c(0, 2, 0),
                kind: SiteKind::Unrelated,
                what: "`pub mod session_reach;` and the `session_reach::gate_knowledge_active` \
                       path in the knowledge layer: the MODULE's name, not the function's",
            },
            Site {
                file: "crates/biorouter-server/src/routes/reply.rs",
                counts: c(4, 7, 0),
                kind: SiteKind::Guard,
                what: "Three additional module qualifiers name the incarnation checks and \
                       `new_turn_reach`, its own row. \
                       `POST /reply`, which runs an agent turn with tools inside the named \
                       session, plus the explicit continuation takeover and group-abandon \
                       recovery mutation. `/agent/cancel` and `/agent/continuation/abandon` reach \
                       the gate for the chat they name only on a keyless daemon, and through \
                       `authorize_agent_control` in `routes/agent.rs` (SD-11); `/interrupt` keeps \
                       the user-action proof on every daemon and reaches no reach gate at all. \
                       The third call is `reachable_subagents`, asked of each subagent a plain \
                       Stop on `/agent/cancel` would also stop, on its OWN chat: the gate admitted \
                       the parent, and a child a mid-run raise made more private than its parent \
                       was stopped and named in `stopped_subagents` for a caller that could not \
                       open it. The fourth is `attach_response`, asked before the frames of a \
                       turn are handed to the request that follows it, as `ObserverSender` asks \
                       for `/sessions/{id}/events`: the turn can make the chat private after \
                       the request was let in",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(0, 12, 0),
                kind: SiteKind::Unrelated,
                what: "the MODULE qualifier twelve times, on no occasion this function. Once on \
                       `session_reach::http_caller`, which filters `GET /schedule/{id}/sessions` \
                       — a listing, gated by `lists_session`. Once on \
                       `session_reach::work_reach` for `POST /schedule/{id}/kill`: the stop \
                       resolves the run to its chat and asks THAT function, exactly as `POST \
                       /active_work/{id}/cancel` does for the same kill, so neither route is \
                       the easier way to stop a private chat's run. Once more on the same \
                       function for `GET /schedule/{id}/inspect`, which hands back the chat a \
                       run is in. Two are `GET /schedule/list`'s redaction: the qualifier on \
                       `http_caller`, and on the `HttpCaller` TYPE in \
                       `redact_unreachable_chats`'s signature — a type, not a decision. SIX, \
                       from 2026-09-14, are `session_reach::schedule_reach` on the six writes — \
                       create, run now, pause, resume, re-time and delete — its own row below; \
                       and the twelfth is `http_caller` again, for `PUT /schedule/{id}`, which \
                       answers with the job and redacts it exactly as the listing does",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session.rs",
                counts: c(8, 13, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}` (the transcript) and `GET /sessions/{id}/export` \
                       (the same transcript, `to_string_pretty`), and — QA 2026-09-10 F0 and \
                       the sweep it asked for — every other route that names a chat: `DELETE \
                       /sessions/{id}` (measured deleting a private chat the read refused, four \
                       of four), `PUT …/name`, `PUT …/user_workflow_values`, the in-place arm \
                       of `POST …/edit_message` (it truncates), `GET …/extensions` and `GET \
                       …/usage`. THIRTEEN refs and still EIGHT calls: the module qualifier on \
                       each of the eight calls, and on `http_caller` for the THREE listings — \
                       `GET /sessions`, `GET /sessions/sidebar`, and, since the 2026-09-12 serve \
                       sweep, `GET /sessions/running`. The two new refs are `http_caller` on \
                       `GET /sessions/insights` and `GET /sessions/activity`, which omit Crew-owned \
                       rows as metadata listings rather than refusing a named chat. ⚠ The refs \
                       are LISTINGS and not additional reach decisions, which is why `calls` did \
                       not move: a listing asks `HttpCaller` whether to SHOW a row and drops it \
                       silently, where a call here refuses the request outright",
            },
            Site {
                file: "crates/biorouter-server/src/routes/skills.rs",
                counts: c(1, 1, 0),
                kind: SiteKind::Guard,
                what: "`POST /skills/session`, which writes a skill's instructions into the \
                       named chat's next turn (QA 2026-09-10, F0's sweep)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/decisions.rs",
                counts: c(1, 1, 0),
                kind: SiteKind::Guard,
                what: "`reach_chat`, the ONE helper every decision route that names a chat asks \
                       before it reads or parses anything about that chat: `GET \
                       /sessions/{id}/decisions` (a page of the decision log, which holds what \
                       was sent, i.e. the chat's own content), `GET …/decisions/summary`, `GET \
                       …/decisions/{decision_id}` (one call with its full context), `GET|PUT \
                       …/decision-settings` and `GET|PUT …/decision-chat` (the PUTs then also \
                       take the user-action proof on a keyed daemon), plus `GET \
                       /decisions/models?sessionId=` and `POST /decisions/decide` with a \
                       `sessionId` (whose decision the service then checks against that chat's \
                       tier, Gate H). One call for nine routes, so the count does not grow with \
                       the routes: a decision route that skipped the helper would not show up \
                       here, and `decisions_tests.rs` drives every one of them instead. The ref \
                       is the module qualifier",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_subagents.rs",
                counts: c(1, 2, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}/subagents`, which names the PARENT chat and answers \
                       with its children's names, models and result lines, so the parent is \
                       gated before its row is read. The second ref is the module qualifier on \
                       `http_caller`, which then filters each child as a listing does: a child \
                       can be more private than its parent",
            },
            Site {
                file: "crates/biorouter-server/src/routes/workflow.rs",
                counts: c(1, 4, 0),
                kind: SiteKind::Guard,
                what: "`POST /workflows/create`, which loads the named chat's whole transcript \
                       and returns a workflow a model wrote from it (QA 2026-09-10, F0's \
                       sweep). The second ref is the module qualifier on `http_caller`, which \
                       filters the knowledge bases the workflow names; the third and fourth \
                       qualify `schedule_reach` for `POST /workflows/schedule` and \
                       `POST /workflows/delete` — a different function, with its own row below",
            },
            Site {
                file: "crates/biorouter-server/src/routes/usage.rs",
                counts: c(0, 1, 0),
                kind: SiteKind::Unrelated,
                what: "the MODULE qualifier on `session_reach::http_caller` for `GET \
                       /usage/report?group=chat`, which names each chat's row through \
                       `lists_session` rather than refusing: a listing of spend, not a route \
                       that names one chat",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_meta.rs",
                counts: c(0, 1, 0),
                kind: SiteKind::Unrelated,
                what: "the MODULE qualifier on `session_reach::http_caller` for `GET \
                       /sessions/changes`, which filters the row changes it reports through \
                       `lists_session` rather than refusing: a feed, like a listing, not a route \
                       that names one chat",
            },
            Site {
                file: "crates/biorouter-server/src/routes/catalog.rs",
                counts: c(0, 1, 1),
                kind: SiteKind::Unrelated,
                what: "the MODULE: its `use` of `HttpCaller` and the qualifier on \
                       `session_reach::http_caller` for `GET /catalog/changes`, which filters \
                       the chat-scoped settings deltas it reports through `lists_session` \
                       rather than refusing (agent-settings S4): a feed, not a route that names \
                       one chat",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_events.rs",
                counts: c(2, 2, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}/events`, which gates before opening the \
                       full-conversation snapshot and rechecks reach before each live event \
                       frame, so a revocation closes both sides of the stream",
            },
            Site {
                file: "crates/biorouter-server/src/routes/status.rs",
                counts: c(1, 3, 0),
                kind: SiteKind::Guard,
                what: "`GET /diagnostics/{id}`, whose zip carries `session.json` straight from \
                       `export_session` (the third spelling of the same transcript) plus \
                       this session's log files, which carry its prompts. It was the one \
                       session-addressing route in the tree with ZERO `session_reach` calls \
                       after the first sweep, and this census could not see that: a file with \
                       no mention of a guard is indistinguishable from a file that needs none. \
                       The 3 refs are the module qualifier three times over. One is the \
                       ordinary one every row above carries: the `session_reach::session_reach(…)` \
                       call names the module and the function on the same line. The other TWO \
                       are in `refusal_body`, the handler-local helper that specialises the \
                       refusal on the keyless arm — it takes a `session_reach::SessionOutOfReach` \
                       and compares against `session_reach::SESSION_REACH_NO_KEY` to tell that \
                       arm from the out-of-reach one, so that a headless daemon is told to run \
                       `biorouter session diagnostics` instead of to use a desktop app it does \
                       not have. Both name a TYPE and a CONSTANT that live beside the gate; \
                       NEITHER is a second decision. That is the distinction this row exists to \
                       record: `calls` stayed at 1 because the route still asks the gate exactly \
                       once and still refuses on exactly its answer, and only the *wording* of \
                       the refusal became route-specific. If `calls` ever moves off 1 here, that \
                       is a real change of the reach decision and not a rewording",
            },
            Site {
                file: "crates/biorouter-server/src/routes/usage_limit.rs",
                counts: c(1, 1, 0),
                kind: SiteKind::Guard,
                what: "`reach_chat`, the one helper both `GET /sessions/{id}/usage-limit` and `PUT \
                       /sessions/{id}/usage-limit` call before reading or writing the named \
                       chat's limit, that `POST /sessions/{id}/settings/changes/{change}/undo` \
                       (`routes/settings.rs`) calls before it reverts a change of the named chat, \
                       and that `PUT /settings/client-state` (`routes/settings.rs`, S4) calls on \
                       the chat a chat-scoped change was issued for before a window's answer to \
                       it counts, and that `POST /sessions/{id}/figures/{figure}/look` \
                       (`routes/figures.rs`) calls before it keeps the look a person picked for a \
                       figure. The ref is the module qualifier on the same line as the call. \
                       The PUT then also needs the user-action proof on a keyed daemon, so a \
                       model cannot lift its own limit, and so do the Undo, the window report \
                       and the figure's look; that proof is not this gate",
            },
            Site {
                file: SESSION_REACH,
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`gate_knowledge_active`, whose GET query and POST body branches each \
                       invoke the same reach gate; and `work_reach`, which asks it for the chat a \
                       piece of running work belongs to, so stopping a chat's work is gated by \
                       the very call that gates reading it",
            },
            Site {
                file: "crates/biorouter-server/src/workspace/turn.rs",
                counts: c(0, 3, 0),
                kind: SiteKind::Unrelated,
                what: "Module qualifiers on two incarnation checks and the shared refusal.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(0, 1, 1),
                kind: SiteKind::Unrelated,
                what: "Imports the module and calls `http_caller` for the human Add route.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/models.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Unrelated,
                what: "`use crate::routes::session_reach::{http_caller, HttpCaller}`: the \
                       MODULE's name. The Models routes name no chat; they resolve the caller \
                       with `http_caller` and ask `model_details_standing`, each its own row",
            },
            Site {
                file: "crates/biorouter-server/src/routes/provider_profiles.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Unrelated,
                what: "`use crate::routes::session_reach::http_caller`: the MODULE's name. The \
                       account routes name no chat; `http_caller` and `model_details_standing` \
                       are each their own row",
            },
            Site {
                file: "crates/biorouter-server/src/routes/setup_fields.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Unrelated,
                what: "`use crate::routes::session_reach::http_caller`: the MODULE's name. The \
                       setup fields route names no chat; `http_caller` and \
                       `model_details_standing` are each their own row",
            },
        ],
    },
    Guard {
        ident: "excluded_crew_sessions",
        defined_in: SESSION_REACH,
        decides: "which Crew-owned sessions an HTTP caller must have omitted from listings and metadata feeds",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /schedule/{id}/sessions`, filtering Crew-owned sessions before the response is built",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`keyset_listing_scope`, which `GET /sessions/sidebar` and the paged `GET /sessions?limit=` (History's first paint) both ask, plus `GET /sessions/insights` and `GET /sessions/activity`, each omitting Crew-owned rows before serialization",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_subagents.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}/subagents`, omitting Crew-owned children from the roster before the plan's counts are derived from it",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_meta.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/changes`, excluding Crew-owned sessions from the long-poll metadata feed",
            },
            Site {
                file: "crates/biorouter-server/src/routes/usage.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /usage/report?group=chat`, moving a Crew-owned chat's spend into the unnamed row before the report is built",
            },
        ],
    },
    Guard {
        ident: "gate_knowledge_active",
        defined_in: SESSION_REACH,
        decides: "the same reach gate for `GET|POST /knowledge/active`, as a layer rather than a \
                  line in the handler",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/mod.rs",
            counts: c(0, 1, 0),
            kind: SiteKind::Guard,
            what: "`from_fn_with_state(state, session_reach::gate_knowledge_active)` on the \
                   nested knowledge router. A REFERENCE, not a call, which is why this census \
                   counts references as wiring: a middleware never appears with parentheses, \
                   and a census that demanded a call would have reported this live gate as dead",
        }],
    },
    Guard {
        ident: "expected_session_incarnation",
        defined_in: SESSION_REACH,
        decides: "Parse an optional session binding and refuse an invalid token.",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/compaction.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "Require the issued identity before saving a per-chat compaction threshold.",
            },
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "The shared session gate checks the request binding after ordinary reach.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "Agent resume and update check the request binding. `direct_job_session` \
                       also compares the optional HTTP binding with the incarnation sampled \
                       before reach and control authorization.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/reply.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Reply captures the binding for admission and the detached turn.",
            },
        ],
    },
    Guard {
        ident: "confirm_session_incarnation",
        defined_in: SESSION_REACH,
        decides: "Whether an expected binding still names the stored chat.",
        status: Status::Wired,
        sites: &[
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "The shared session gate validates the request binding.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(4, 0, 0),
                kind: SiteKind::Guard,
                what: "Agent resume and update check the stored identity at their operation \
                       boundaries. Background tool jobs confirm the sampled incarnation after \
                       reach and control authorization, then again after resolving the agent \
                       and before starting a job or dispatching its lifecycle action.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/reply.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Reply checks the binding again before starting the detached turn.",
            },
            Site {
                file: "crates/biorouter-server/src/workspace/turn.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "The detached runner and its setup check revalidate the original binding.",
            },
        ],
    },
    Guard {
        ident: "reaches_stored_session",
        defined_in: SESSION_REACH,
        decides: "Apply singular session reach to the tier in a bound snapshot.",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/compaction.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Check the chat tier inside the identity-bound snapshot.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "Check the origin chat before and after reading the live model.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "Check the stream target before and after reading the live model.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Authorize the bound Open Chat snapshot before returning its contents.",
            },
        ],
    },
    Guard {
        ident: "session_changed",
        defined_in: SESSION_REACH,
        decides: "Return a nondisclosing refusal for an invalid, missing or replaced binding.",
        status: Status::Wired,
        sites: &[
            Site {
                file: SESSION_REACH,
                counts: c(1, 1, 0),
                kind: SiteKind::Guard,
                what: "Return the same refusal for a malformed token and for a failed stored match.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Refuse a replaced session while preparing an agent resume.",
            },
            Site {
                file: "crates/biorouter-server/src/workspace/turn.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Publish the same message and abandon a prepared turn after the binding changes.",
            },
        ],
    },
    Guard {
        ident: "refuse_unless_reachable",
        defined_in: SESSION_REACH,
        decides: "the pure decision under the gate: enforced × target tier × proof → reach or \
                  refusal",
        status: Status::WiredThrough("session_reach"),
        sites: &[Site {
            file: SESSION_REACH,
            counts: c(9, 0, 0),
            kind: SiteKind::Guard,
            what: "`new_turn_reach`, on the tier a new turn would run with; and \
                   `session_reach` itself, which is this predicate plus the two lookups that \
                   feed it; and since QA's 2026-09-10 sweep `HttpCaller::admits` (a listing is \
                   the rows this decision admits, one at a time — the one spelling that both \
                   `lists_session` and, for running work, `lists_work` are) and \
                   `HttpCaller::reach_knowledge_base` (the same decision with a knowledge base \
                   as the target); `work_reach`'s arm for running work that names no chat, \
                   whose target is `Unreadable` because there is no chat to resolve; and, from \
                   the adversarial review of 2026-09-12, `HttpCaller::mints_knowledge_base` — \
                   whether a caller may TAKE a base id, asked at `TargetTier::Unreadable` and \
                   WITHOUT the id, because create refuses one that is taken and an answer that \
                   varied with the id would say which private bases exist. And, from 2026-09-14, \
                   `schedule_reach` TWICE: once at `Unreadable` to answer an admitted caller \
                   without reading the store or the provider registry (the `lists_work` \
                   observation), and once on the schedule's resolved work. The eighth call is \
                   `reaches_stored_session`, for callers holding a bound session snapshot. \
                   Reusing the predicate across subjects is deliberate: a second spelling of it is what this census exists to stop. \
                   ⚠ This row read `four` on both sides of the #237 merge — each branch added \
                   a subject and neither could see the other's — which is exactly the arithmetic \
                   this census is here to refuse to take on trust",
        }],
    },
    Guard {
        ident: "http_caller",
        defined_in: SESSION_REACH,
        decides: "who is asking, resolved ONCE per request: the stated capability, the \
                  user-action proof, DR-15's switch, and — on a serve daemon only — the \
                  operator's tier for a request carrying the served document's cookie",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/compaction.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "Resolve the caller for the identity-bound compaction preference read.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/apps.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /apps/{id}/export`, whose full export carries knowledge bases out \
                       of the machine — resolved once for the whole export, then asked of each \
                       base",
            },
            Site {
                file: "crates/biorouter-server/src/routes/usage.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /usage/report?group=chat`, the spend of every chat by name, \
                       resolved once for the whole report, then asked of each chat",
            },
            Site {
                file: "crates/biorouter-server/src/routes/active_work.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /active_work`, every running shell command and subagent prompt on \
                       the machine, each row shown by the chat it belongs to — resolved once for \
                       the whole list",
            },
            Site {
                file: "crates/biorouter-server/src/routes/models.rs",
                counts: c(4, 0, 1),
                kind: SiteKind::Guard,
                what: "The four Models routes (`GET /models/status`, `POST /models/checks`, \
                       `GET /models/checks/{id}` and its cancel), each resolving the caller \
                       once to ask `model_details_standing`: private rows and job details are \
                       reduced, and a private target refused, for a caller without it. The \
                       import names the function once",
            },
            Site {
                file: "crates/biorouter-server/src/routes/provider_profiles.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`GET /config/provider_profiles`, resolving the caller once for the whole \
                       list to ask `model_details_standing`: a private provider's account \
                       settings are withheld from a caller without it. The import names the \
                       function once",
            },
            Site {
                file: "crates/biorouter-server/src/routes/setup_fields.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`GET /config/setup_fields/{target}`, resolving the caller once to ask \
                       `model_details_standing`: a private provider's saved values are reduced \
                       for a caller without it. The import names the function once",
            },
            Site {
                file: "crates/biorouter-server/src/routes/knowledge.rs",
                counts: c(4, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /knowledge/bases` (a private base omitted from a caller that \
                       cannot open it), both halves of `/knowledge/active` (the selection \
                       filtered, and a write unable to move what its caller cannot see), and \
                       `POST /knowledge/bases` — which refused a taken id and so answered \
                       whether a PRIVATE base held it (adversarial review 2026-09-12)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "The dictionary task resolves the caller for bias and recording. Stream \
                       admission resolves it before returning the session identity, and \
                       `stream_target` checks the tier of the bound chat snapshot.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(8, 0, 0),
                kind: SiteKind::Guard,
                what: "The listing, four history writes, both settings handlers and Open Chat each \
                       resolve their caller before consulting the selected entry or the store.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(16, 0, 0),
                kind: SiteKind::Guard,
                what: "every `/dictionary/*` handler (PR-16, DD-37, DD-38), each resolving its \
                       caller once for the listing decision, the write rules, the stamp and \
                       private standing: the listing, edit, delete, tier change, the bulk \
                       routes' shared reader, import, export, observations, both halves of the \
                       settings, since PR-23 the agent row Undo \
                       (`POST /dictionary/entries/{id}/undo-agent-add`) and the activation \
                       choice (`POST /dictionary/activation`, DD-56); plus \
                       `admit_dictionary_attach`, which `POST /agent/add_extension` asks before \
                       it attaches the Dictionary to a chat, by the activation choice's own rule \
                       (DD-56, owner decision 2026-11-13); and since 2026-11-13 starting and \
                       stopping **Find words in my recent chats** \
                       (`POST /dictionary/suggestions/scan` through `admit_scan`, and \
                       `POST /dictionary/suggestions/scan/stop`). Reading the scan's progress \
                       resolves no caller: it is counts only, never a term or a chat",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /schedule/{id}/sessions`, a schedule's runs by name and directory; \
                       `GET /schedule/list`, which resolves the caller ONCE for the whole \
                       listing and then redacts each row's chat-naming fields; and `PUT \
                       /schedule/{id}`, which answered with the whole job and so handed a \
                       secret-only caller the `creator_session_id` the listing redacts \
                       (measured on 1038a113) — now redacted the same way",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_meta.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/changes`, resolved ONCE for the life of the long poll: \
                       every change carries a chat's provider, model and privacy tier, and a \
                       secret-only caller naming a private chat was told all three on every \
                       switch (measured on 1038a113)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/catalog.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /catalog/changes`, resolved ONCE for the life of the long poll: a \
                       chat-scoped settings delta names its chat and, for a window-owned one \
                       such as `this_chat.effort`, carries the value (agent-settings S4)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session.rs",
                counts: c(5, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions` and `GET /sessions/sidebar` — QA 2026-09-10 M1, every \
                       chat on the machine, titled, to a secret-only caller — and, since the \
                       2026-09-12 serve sweep, `GET /sessions/running`, `GET /sessions/insights` \
                       and `GET /sessions/activity`, which each resolve one caller before \
                       filtering the rows they expose",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_subagents.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}/subagents`, resolved ONCE for the whole roster after \
                       the parent's own gate, then asked of every child row",
            },
            Site {
                file: SESSION_REACH,
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`gate_knowledge_base`, the layer on every `/knowledge/bases/{id}` route, \
                       `gate_dictionary_entry`, the layer on every `/dictionary/entries/{id}` \
                       route (PR-16), and `gate_dictation_history_entry`, the layer on every \
                       `/dictation/history/{id}` route (DD-96)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/workflow.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /workflows/create`, whose workflow names the chat's knowledge \
                       bases — filtered to the ones its caller may open",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Resolve the caller before authorizing Add to dictionary and checking its provenance.",
            },
        ],
    },
    Guard {
        ident: "settings_caller",
        defined_in: SESSION_REACH,
        decides: "who a settings change made from a chat is, at the dictionary's and the \
                  dictation history's doors (agent settings S3, Part B): the chat's own request \
                  is a caller holding only the daemon secret, with no stated capability; a \
                  change the person approved on a card carries the user-action proof",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/settings_tools/records.rs",
            counts: c(6, 0, 0),
            kind: SiteKind::Guard,
            what: "The dictionary's and the dictation history's settings records: each reads its \
                   switches as the chat's own caller, writes through the owner's lifted writer \
                   with the caller for the change's standing, and asks the door whether it \
                   refuses the chat's own request, which turns a direct change into a card",
        }],
    },
    Guard {
        ident: "lists_session",
        defined_in: SESSION_REACH,
        decides: "whether a listing may show a caller a chat of a given classification: \
                  exactly the singular gate's answer for that row, so omission and never \
                  redaction",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`linked_chats` (DD-96), whether a history entry's chat id is shown: only \
                       when the chat now holding the id has the incarnation the entry recorded \
                       and this caller may list it at the tier it has NOW, so an entry \
                       dictated into a private chat and then made public never hands that \
                       chat's id to a public caller. ONE decision written as two calls, one \
                       per arm of the resolved tier (`Public`, `Private`); an unreadable chat \
                       shows no id at all. Omission of the field, never a refusal",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /schedule/{id}/sessions`, filtered BEFORE its limit",
            },
            Site {
                file: "crates/biorouter-server/src/routes/usage.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /usage/report?group=chat`, whether a chat's row may carry its name and \
                       id. A chat the caller may not list keeps its spend in one unnamed row, so \
                       the report's total never drops what was spent and no title, id or count \
                       of what was withheld reaches the caller",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_meta.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/changes`: ONE predicate (the `may_show` closure) asked of \
                       the rows the poll observes, of the tier each change was recorded with, \
                       and — through `visible_changes` — of that chat's row as it is NOW. \
                       Observed only for chats the caller could open, so naming a private chat \
                       cannot make the poll publish — and so answer, or move the revision — when \
                       that chat's row moves; answered only with changes to chats the caller \
                       could still open, since the ring is process-wide, holds rows other \
                       windows watch, and keeps a change stamped with the tier its chat had \
                       then (a chat that went private kept leaking its earlier public binding, \
                       independent QA 2026-09-14). The second call asks it once at `Private`, \
                       so a caller that could open every chat is answered without reading a row \
                       back",
            },
            Site {
                file: "crates/biorouter-server/src/routes/catalog.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /catalog/changes` (agent-settings S4): asked once at `Private`, so a \
                       caller that could open every chat is answered without reading a row, \
                       and, through `visible_changes`, of the chat each chat-scoped settings \
                       delta names, AS IT IS NOW. A withheld delta is dropped from the answer \
                       and the poll parks on to its deadline, so how soon it returns says \
                       nothing about a chat the caller could not open. The third call (S5) asks \
                       once at `Private` before a machine-wide window delta carrying a value \
                       that is a secret or an identifier \
                       (`settings::window::withheld_from_public`) goes out: a caller without \
                       private standing is not sent that delta",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions`, filtered row by row, and `keyset_listing_scope` ONCE \
                       — asked by `GET /sessions/sidebar` and by the paged `GET /sessions?limit=` \
                       alike (V1-R3-2), so the two cannot admit different chats. It asks whether \
                       this caller is shown private chats and hands the \
                       answer to SQL as a predicate. It used to ask per row of a scan over the \
                       unfiltered ordering and resume from the position it reached, which made \
                       the continuation value a count of the rows it hid (adversarial review \
                       2026-09-12)",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session_subagents.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/{id}/subagents`, asked of each child's OWN classification \
                       (a child can be more private than its parent), BEFORE the plan is \
                       recomputed from the rows that survive, so a phase neither counts nor \
                       names a child the caller was not listed",
            },
        ],
    },
    Guard {
        ident: "lists_work",
        defined_in: SESSION_REACH,
        decides: "whether a listing of RUNNING WORK may show a caller a row belonging to a given \
                  chat — or to none. The chat is resolved metadata-only, and a row naming no \
                  chat, or one that cannot be read, is answered as a private chat's row: its \
                  command came from some chat and nothing says whose",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/active_work.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`visible_items`, which `GET /active_work` passes every row through — \
                   background jobs, foreground commands, subagents, detached turns and scheduled \
                   runs alike — after one `http_caller` for the whole list",
            },
            Site {
                file: "crates/biorouter-server/src/routes/session.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`GET /sessions/running`, whose every row IS a chat id — so the id is \
                       shown exactly when `GET /active_work` would show that chat's work. It \
                       holds ids and not rows, which is why it takes this predicate rather than \
                       `lists_session`: the chat must be resolved, resolution can fail, and a \
                       turn held on a chat this daemon cannot read is answered as a private \
                       chat's",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(4, 0, 0),
                kind: SiteKind::Guard,
                what: "`redact_unreachable_chats`, four times: `GET /schedule/list` asks once for \
                       a row's `current_session_id` and once for its `creator_session_id`, \
                       because the two can name DIFFERENT chats. The other two, from 2026-12-22, \
                       decide whether the row keeps the record of its last run (`last_attempt`, \
                       `last_error`): once with no chat, which only a caller with private \
                       standing is admitted to, and once for each chat that record names. \
                       ⚠ Reusing this predicate \
                       rather than writing a `may_name_chat` beside it is the point — 'may this \
                       caller be told this chat exists' must have ONE spelling, and a second \
                       one is the drift this census exists to catch. What differs is only what \
                       a `false` does: `/active_work` drops the row, this drops the field, \
                       because a schedule is not a chat and an idle one names none",
            },
        ],
    },
    Guard {
        ident: "work_reach",
        defined_in: SESSION_REACH,
        decides: "whether an HTTP caller naming RUNNING WORK by its own handle may stop it: the \
                  work's chat through `session_reach` itself, and work that names no chat — or a \
                  handle that names nothing — as an unreadable target, refused in the same words",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/active_work.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /active_work/{id}/cancel`, after the id is resolved to its chat \
                       (the registry entry's, or the running schedule's) and before the \
                       registry's cancel action or the scheduler's kill. It stopped any chat's \
                       work for a caller holding only the daemon secret",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /schedule/{id}/kill`, which stops the SAME run as the cancel route \
                       above, reached by the schedule id instead of the work handle. ⚠ This \
                       second call site is not redundancy: while it was missing, the gate on \
                       the row above protected nothing for its `sched:` arm, because a caller \
                       refused there re-issued the request one URL over and stopped the run \
                       anyway. Both now resolve the run to its chat first, and both pass that \
                       chat to `kill_running_job_in_session` so a run that changed under the \
                       decision is refused rather than stopped. The second call is `GET \
                       /schedule/{id}/inspect`, which answered any secret-holder with the chat \
                       a schedule is running in — the association the listing beside it \
                       redacts, handed over whole one route away",
            },
        ],
    },
    Guard {
        ident: "schedule_reach",
        defined_in: SESSION_REACH,
        decides: "whether an HTTP caller may create, run, re-time, pause, resume or remove a \
                  SCHEDULE: its work is private when a chat it names (creator, current run) is \
                  private or unreadable, or when the model its runs bind is private; an id that \
                  names no schedule is answered as a private one. The same pure decision as \
                  every other row, so work that is public stays open to any secret holder. An \
                  admission also says whether the caller could reach private work at all, and \
                  each arming door records that on the job, because a run resolves its model \
                  again when it starts (`scheduler::scheduled_run_refusal`)",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(6, 0, 0),
                kind: SiteKind::Guard,
                what: "the six writes: `POST /schedule/create` (the job about to be made, which \
                       names no chat and so runs on the configured default), `POST \
                       /schedule/{id}/run_now`, `/pause`, `/unpause`, `PUT /schedule/{id}` and \
                       `DELETE /schedule/delete/{id}`, each on the job resolved before anything \
                       changes. All six answered a caller holding only the daemon secret on \
                       1038a113 — run now with a new chat on a private model",
            },
            Site {
                file: "crates/biorouter-server/src/routes/workflow.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /workflows/schedule`, which adds, re-times or removes the schedule \
                       of a saved workflow through the same scheduler. ⚠ Not redundancy: without \
                       it a caller refused at `/schedule/create` re-issued the request one URL \
                       over. The second call is `POST /workflows/delete`, asked of every matching \
                       schedule before any registration or the workflow source is removed",
            },
        ],
    },
    Guard {
        ident: "schedule_work",
        defined_in: "crates/biorouter/src/scheduler.rs",
        decides: "THE definition of a schedule's private work: a chat it names (creator, \
                  current run) is private or unreadable, or the model its runs bind — \
                  `scheduled_run_provider_name`'s declared tier — is private. Every door that \
                  changes a schedule, and every list that describes one, answers with this one \
                  function, so the HTTP routes, the slash commands and the schedule tool cannot \
                  drift into two definitions",
        status: Status::Wired,
        sites: &[
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`schedule_reach`, for an unproven public caller naming a schedule that \
                       exists — the six `/schedule/…` writes and `POST /workflows/schedule`",
            },
            Site {
                file: "crates/biorouter-server/src/routes/schedule.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`redact_unreachable_chats`, for a caller without private standing: `GET \
                       /schedule/list` and the answer of `PUT /schedule/{id}` keep every row, \
                       and a row whose work is private loses the record of its last run (the \
                       model, the chat and the error)",
            },
            Site {
                file: "crates/biorouter/src/agents/recurring.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`Agent::slash_verb_reaches`, which every `/schedule remove|delete|run|\
                       pause|unpause|resume` and `/loop stop <id|all>` asks before it changes \
                       anything, for a chat that is not on a private model. Independent QA, \
                       2026-09-14: `Agent::reply` runs `execute_command` before any model \
                       call, and a public chat accepts `POST /reply` from any holder of the \
                       daemon secret, so the verbs paused, ran and removed a private chat's \
                       schedule for a caller the HTTP routes refused. From 2026-12-22 the same \
                       method decides what such a chat is TOLD: which schedules the `/loop` and \
                       `/schedule` lists and `platform__manage_schedule`'s `list` name \
                       (`Agent::listed_schedules`), what `inspect` answers, and whether the \
                       tool reports the outcome of a change the person allowed. The tool asks \
                       this method, not `schedule_work` itself, so it has no row of its own. \
                       The import is the module's `use` of it",
            },
        ],
    },
    Guard {
        ident: "default_bind_refused",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "DR-16 through a RESTORE: whether a chat that records no model may be bound to \
                  a PRIVATE configured default on the caller's standing (`DefaultBind`), which \
                  `routes::agent::RestoreStanding` decides by `new_chat_bind_decision` — the \
                  proof on a keyed daemon, SD-12's launch-pinned exemption on a keyless one",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/agent.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`Agent::restore_provider_from_session`, the ONE place a restore binds \
                       the default, asked of the constructed instance's own tier before \
                       anything is bound. Independent QA, 2026-09-14: with only the daemon \
                       secret, `POST /agent/restart` of a chat whose row named no provider \
                       wrote `versa_azure` onto it",
            },
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`RestoreStanding::refuse_before_restoring`, the same predicate asked of \
                       the DECLARED tier by every door before it changes anything — `POST \
                       /agent/restart` before it evicts the agent, `POST \
                       /agent/update_working_dir` before it writes the directory, and a \
                       workspace turn injected into a cold chat before it hydrates one",
            },
        ],
    },
    Guard {
        ident: "mints_knowledge_base",
        defined_in: SESSION_REACH,
        decides: "whether a caller may take a knowledge-base id at all — asked WITHOUT the id, \
                  because create refuses one that is taken and an answer that varied with the id \
                  would say which private bases exist",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/knowledge.rs",
            counts: c(1, 0, 0),
            kind: SiteKind::Guard,
            what: "`POST /knowledge/bases`, before `create_base_in` reads the id — which used \
                   to answer a guessed private id with `400 … already exists at <absolute \
                   path>` to a caller holding nothing but the daemon secret",
        }],
    },
    Guard {
        ident: "reach_knowledge_base",
        defined_in: SESSION_REACH,
        decides: "whether an HTTP caller naming a knowledge base may reach it: the chat gate's \
                  decision with the base's tier as the target, an absent or malformed id \
                  answered as a private one",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/apps.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /apps/{id}/export`: each knowledge base a full export would carry, \
                       the decision `GET /knowledge/bases/{id}/export` gets — a base out of the \
                       caller's reach is left out of the zip and named in its report",
            },
            Site {
                file: "crates/biorouter-server/src/routes/knowledge.rs",
                counts: c(4, 0, 0),
                kind: SiteKind::Guard,
                what: "the bases listing's filter, the selection response's filter, and \
                       `POST /knowledge/active`'s two uses: the refusal for pinning a base the \
                       caller cannot reach, and the predicate `set_selection_within` merges by",
            },
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`gate_knowledge_base`, which asks it for every `/knowledge/bases/{id}` \
                       route before the handler runs",
            },
            Site {
                file: "crates/biorouter-server/src/routes/workflow.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /workflows/create`: a generated workflow's visible bases, and its \
                       default one",
            },
        ],
    },
    Guard {
        ident: "gate_knowledge_base",
        defined_in: SESSION_REACH,
        decides: "the knowledge-base reach gate, as ONE route layer on the sub-router holding \
                  exactly the routes that name a base by `{id}`",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/knowledge.rs",
            counts: c(0, 1, 0),
            kind: SiteKind::Guard,
            what: "`route_layer(from_fn_with_state(svc, session_reach::gate_knowledge_base))` \
                   in `knowledge::router`. A REFERENCE, as `gate_knowledge_active`'s is: a \
                   middleware never appears with parentheses",
        }],
    },
    Guard {
        ident: "target_tier",
        defined_in: SESSION_REACH,
        decides: "resolves the named session's tier metadata-only, failing closed to Unreadable",
        // Dictation now checks the tier in its bound session snapshot. The remaining
        // callers are this module's session gate and running-work listing.
        status: Status::WiredThrough("session_reach"),
        sites: &[
            Site {
                file: SESSION_REACH,
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`session_reach`'s tier lookup, deliberately `with_messages: false` so \
                       resolving a tier is never the way to load the transcript being refused; \
                       and `HttpCaller::lists_work`'s, for a row of running work that names a \
                       chat — the same lookup, so an unreadable chat fails closed there too. \
                       `schedule_reach` asked it once per chat a schedule names until \
                       2026-09-14, when that decision moved whole into \
                       `scheduler::schedule_work` so the `/schedule` and `/loop` slash verbs \
                       could answer with the same definition rather than a second one",
            },
        ],
    },
    Guard {
        ident: "dictation_standing",
        defined_in: SESSION_REACH,
        decides: "whether private dictionary entries may shape a caller's dictation (PR-15, \
                  DD-29, DD-30): the user action proof or a private provider stated in \
                  `X-Caller-Provider`, never a `serve` daemon's operator tier (SD-10)",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "Read for the open stream's target admission and for the dictionary task.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(5, 0, 0),
                kind: SiteKind::Guard,
                what: "Dictionary listing and write responses use private standing to decide \
                       whether to expose usage information.",
            },
            Site {
                file: SESSION_REACH,
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`authorizes_dictionary_write` (a private add or import without private \
                       standing is refused on a daemon with no key) and \
                       `dictionary_write_stamp` (such a daemon stamps a write with the \
                       caller's standing): the same standing a dictation is biased by, never \
                       the served operator's tier",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Private standing controls the usage information in the Add response.",
            },
        ],
    },
    Guard {
        ident: "model_details_standing",
        defined_in: SESSION_REACH,
        decides: "whether a caller may see a private model's details on the Models routes \
                  and start or stop a check of a private model (SD-22): the user action \
                  proof, a private provider stated in `X-Caller-Provider`, or a `serve` \
                  daemon's Private operator tier (SD-10)",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/models.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`standing`, which every Models route asks once: reduced rows and job \
                       views (`reduce_for`, `reduce_job`), Check all leaving private rows out, \
                       and the refusal of a private target to start or cancel",
            },
            Site {
                file: "crates/biorouter-server/src/routes/provider_profiles.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "The account list: a private provider's account settings (its address \
                       among them) are cleared and the row marked reduced for a caller without \
                       private standing; names, the person's own labels, stay",
            },
            Site {
                file: "crates/biorouter-server/src/routes/setup_fields.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "The setup form of a private provider or account: its saved values are \
                       left out for a caller without private standing, the same reduction the \
                       Models routes make",
            },
        ],
    },
    Guard {
        ident: "lists_dictionary_entry",
        defined_in: SESSION_REACH,
        decides: "whether a caller may be shown a dictionary row of a tier (PR-16, DD-37): \
                  the listing decision a chat of that classification gets, omission and \
                  never a count",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "`listable`, the one per row test the listing, the row an edit or a \
                       delete names, and the ids a bulk route names all ask, again under the \
                       store's lock before each write; the tiers the same letters warning and \
                       the import counts consult (`reach_of`); and whether an observation's \
                       stamp is a tier the caller may list (a silent no op when not)",
            },
            Site {
                file: SESSION_REACH,
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`authorizes_dictionary_write`, which admits a keyless write only for a \
                       row the caller can list, and `gate_dictionary_entry`, which answers an \
                       unlisted id exactly as a missing one",
            },
        ],
    },
    Guard {
        ident: "authorizes_dictionary_write",
        defined_in: SESSION_REACH,
        decides: "whether a caller may make a dictionary write (PR-16, DD-38), from the \
                  request alone: the proof on a daemon that holds a key; on one that holds \
                  none, a listable row, with tier changes, raised settings and a private add \
                  without private standing refused with the host sentences",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(13, 0, 0),
                kind: SiteKind::Guard,
                what: "the other writes and the export: edit, delete, the tier change (again \
                       after the gate, right before the tier proof is built), the bulk routes' \
                       shared reader, import, export, observations, the settings change, the \
                       settings answer's `authority`, which asks once for managed writes and \
                       separately for deletion with the same caller proof and row reach, so \
                       neither control is offered when its route would refuse, the agent \
                       row Undo (PR-23), which asks with the row's listed tier before the \
                       store write, and **Find words in my recent chats** (2026-11-13): \
                       starting the scan (`admit_scan`, a public entries write, since the scan \
                       writes only public suggestions) and stopping it",
            },
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`gate_dictionary_entry`, which decides the tier route before it reads \
                       the id, so its answer is the same for every id",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Judge the requested write tier before looking up any provenance.",
            },
            Site {
                file: SERVER_SETTINGS_RECORDS,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`DictionaryRecord::door_asks_person` (S3 Part B): asked with the chat's \
                       own caller and the raise the move names, before any card or write, so a \
                       change the registry calls direct and this door refuses the chat becomes \
                       a card. The write itself passes this guard again inside \
                       `write_dictionary_settings`",
            },
        ],
    },
    Guard {
        ident: "dictionary_write_stamp",
        defined_in: SESSION_REACH,
        decides: "the tier a dictionary write is stamped with (PR-16, Who stamps the tier): \
                  the person's choice on a daemon that holds a key, the caller's standing on \
                  one that holds none, and never a tier a client sends",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "An edit whose higher stamp lands in the private twin, and the import default.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Choose the Add row tier before reading provenance.",
            },
        ],
    },
    Guard {
        ident: "gate_dictionary_entry",
        defined_in: SESSION_REACH,
        decides: "the route layer on every `/dictionary/entries/{id}` route (PR-16, oracle \
                  rule 2): 404 with MSG-NOT-FOUND for a missing id and an unlisted one alike, \
                  and the tier route's authority decided before the id is read",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/dictionary.rs",
            counts: c(0, 1, 0),
            kind: SiteKind::Guard,
            what: "`route_layer(from_fn(session_reach::gate_dictionary_entry))` on \
                   `entry_routes()` in `routes`. A REFERENCE, as `gate_knowledge_base`'s is: a \
                   middleware never appears with parentheses",
        }],
    },
    // ------------------------------------------------- the dictation history
    // (DD-96, P-17, SD-20). The person's own record of what they dictated: stricter
    // than the dictionary on purpose, because a stated private capability is a
    // model's, and no model lists the history over HTTP.
    Guard {
        ident: "lists_dictation_history_entry",
        defined_in: SESSION_REACH,
        decides: "whether a caller may be shown a dictation history entry of a tier (DD-96, \
                  P-17): public entries to every holder of the secret, private entries to the \
                  person alone (the user action proof, or the served person on a daemon with \
                  no key, SD-20) and to everyone with tiers switched off; never to a stated \
                  private capability or the served operator's tier. Omission, never a count",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(8, 0, 0),
                kind: SiteKind::Guard,
                what: "the listing's `visible` predicate, which the store applies BEFORE the \
                       limit and the `total`, so a private entry never uses up a public \
                       caller's page or shows in its count; the `admits` predicate of every \
                       write the store applies under its lock (the single delete, the bulk \
                       delete, the clear and the tier change), so an entry the caller may not \
                       list is skipped as missing; `entry_view`'s `private_terms`, shown only \
                       to a caller that may list private entries; and the settings answer's \
                       `list_private` allowance. `visible_entry` also checks an explicitly selected \
                       source for Open Chat or Add to dictionary.",
            },
            Site {
                file: SESSION_REACH,
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`authorizes_dictation_history_write`'s keyless arm, which answers a \
                       write naming an entry the caller cannot list as a missing one, and \
                       `gate_dictation_history_entry`, which answers an unlisted id exactly as \
                       a missing one, before the handler runs",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary/add.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Revalidate the selected row under the history lock before a dictionary write.",
            },
        ],
    },
    Guard {
        ident: "records_dictation_history",
        defined_in: SESSION_REACH,
        decides: "whether a dictation stream is kept in the history (DD-96, P-17): a stream \
                  the person started, the user action proof on a daemon that holds a key and \
                  the served person on one that holds none (SD-20). A holder of the secret \
                  who uploads audio gets its transcript and leaves no entry",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/dictation.rs",
            counts: c(2, 0, 0),
            kind: SiteKind::Guard,
            what: "The dictionary task carries this decision in `HistoryFacts` and the open \
                      stream also checks it before reading the target identity. A refused \
                      recording never reaches `record_history`.",
        }],
    },
    Guard {
        ident: "authorizes_dictation_history_write",
        defined_in: SESSION_REACH,
        decides: "whether a caller may make a dictation history write (DD-96, SD-20), from the \
                  request alone, before any entry is read: the proof on a daemon that holds a \
                  key (MSG-HISTORY-AGENT otherwise); on one that holds none, deletes and clears \
                  of listable entries and lowered settings, with tier changes and raised \
                  settings the served person's and otherwise refused with the host sentences",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/dictation_history.rs",
                counts: c(6, 0, 0),
                kind: SiteKind::Guard,
                what: "every write, each before the store is touched: the single delete, the \
                       bulk delete, the clear, the tier change (again after the gate, so the \
                       handler refuses on its own if it is ever mounted without it) and the \
                       settings change; and `authority_of`'s one `ask`, which the settings \
                       answer's `write`, `tier_change` and `raise_settings` allowances are all \
                       built from, so no control is offered when its route would refuse",
            },
            Site {
                file: SESSION_REACH,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`gate_dictation_history_entry`, which decides the tier route before it \
                       reads the id, so its answer is the same for every id",
            },
            Site {
                file: SERVER_SETTINGS_RECORDS,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`DictationHistoryRecord::door_asks_person` (S3 Part B): asked with the \
                       chat's own caller and the raise the move names, before any card or \
                       write, so a change the registry calls direct and this door refuses the \
                       chat becomes a card. The write itself passes this guard again inside \
                       `write_dictation_history_settings`",
            },
        ],
    },
    Guard {
        ident: "gate_dictation_history_entry",
        defined_in: SESSION_REACH,
        decides: "the route layer on every `/dictation/history/{id}` route (DD-96): 404 with \
                  MSG-HISTORY-NOT-FOUND for a malformed, missing or unlisted id alike, and the \
                  tier route's authority and the managed `history` key decided before the id \
                  is read",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/dictation_history.rs",
            counts: c(0, 1, 0),
            kind: SiteKind::Guard,
            what: "`route_layer(from_fn(session_reach::gate_dictation_history_entry))` on \
                   `entry_routes()` in `routes`. A REFERENCE, as `gate_dictionary_entry`'s is: \
                   a middleware never appears with parentheses",
        }],
    },
    // ----------------------------------------------------- extension tiering
    Guard {
        ident: "resolve_extension",
        defined_in: EXTENSIONS,
        decides: "an extension's tier AND affiliation together, from the registry plus \
                  provenance: one resolution, one call (DR-26)",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /agent/add_extension`",
            },
            Site {
                file: "crates/biorouter/src/agents/extension_manager.rs",
                counts: c(5, 0, 0),
                kind: SiteKind::Guard,
                what: "add / list / dispatch / tool-listing paths of the extension manager, \
                       and `cross_affiliation_preview` (Models PR 4), which resolves each \
                       enabled extension to say what a switch to a model nobody bound yet \
                       would warn about",
            },
            Site {
                file: "crates/biorouter/src/agents/subagent_tool.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "subagent spawn, which builds a whole new agent and so cannot inherit a \
                       capability",
            },
            Site {
                file: "crates/biorouter/src/marketplace.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "the live-registry anti-downgrade path, which raises a registry row to any \
                       stricter built-in or previously learned extension authority",
            },
            Site {
                file: "crates/biorouter/src/privacy/refusal.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`extension_enable_refusal`, the ONE enable gate, the resolution the \
                       tier arm and the affiliation arm both read off, which is why there is \
                       one of it. It absorbed the two separate resolutions that used to sit in \
                       `extension_manager_extension.rs` and `workspace_extension.rs`, one per \
                       copy of that gate",
            },
            Site {
                file: EXTENSIONS,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`resolve_in`, the testable inner form",
            },
            Site {
                file: "crates/biorouter/src/privacy/mod.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Guard,
                what: "the `pub use` re-export",
            },
        ],
    },
    Guard {
        ident: "is_registry_private",
        defined_in: EXTENSIONS,
        decides: "whether the compiled or live registry classifies an extension ID as private",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/extension_rename.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`older_reader_recognizes`, which accepts an additional alias only when \
                       every ID in the rename is public",
            },
            Site {
                file: "crates/biorouter/src/extension_install/transaction.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`record_marketplace_provenance`, which compares the previous and incoming \
                       registry IDs to reject a privacy downgrade",
            },
        ],
    },
    Guard {
        ident: "classify_extension",
        defined_in: EXTENSIONS,
        decides: "an extension's tier from its bare name",
        status: Status::Unwired(
            "Deliberate and not a defect: production resolves tier and affiliation together \
             through `resolve_extension`, which consults the registry and provenance rather \
             than joining on a name. Recorded so the zero is on the record as a decision \
             rather than as an oversight; those two look identical from the outside, which \
             is the whole reason this census exists.",
        ),
        sites: &[Site {
            file: "crates/biorouter/src/privacy/mod.rs",
            counts: c(0, 0, 1),
            kind: SiteKind::Guard,
            what: "the `pub use` re-export, an import, and imports are not wiring",
        }],
    },
    Guard {
        ident: "classify_extension_entry",
        defined_in: EXTENSIONS,
        decides: "the same classification for a configured extension entry rather than a bare \
                  name",
        status: Status::Unwired(
            "Superseded by `resolve_extension` (DR-26 / Task 47: affiliation rides the same \
             resolution, in the same call). Its one call site is inside `classify_extension`, \
             which is itself unwired: a two-link dead chain, which is why it is filed here \
             rather than as `WiredThrough`.",
        ),
        sites: &[
            Site {
                file: EXTENSIONS,
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "called by `classify_extension`, itself unwired",
            },
            Site {
                file: "crates/biorouter/src/privacy/mod.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Guard,
                what: "the `pub use` re-export",
            },
        ],
    },
    Guard {
        ident: "private_extension_ids",
        defined_in: EXTENSIONS,
        decides: "enumerates the private extension ids",
        status: Status::Unwired(
            "Intended, and its own doc says so: the one legitimate reader is the disclosure \
             test in `privacy::refusal`. A production caller appearing here would mean some \
             path is deciding by enumeration instead of by classification.",
        ),
        sites: &[Site {
            file: "crates/biorouter/src/privacy/mod.rs",
            counts: c(0, 0, 1),
            kind: SiteKind::Guard,
            what: "the `pub use` re-export",
        }],
    },
    // --------------------------------------------- curated rows: guards that
    // live outside the three completeness modules.
    Guard {
        ident: "visible_to",
        defined_in: "crates/biorouter/src/privacy/mod.rs",
        decides: "VIS: the one crossing between the capability lattice and the classification \
                  lattice, which every other visibility predicate is defined in terms of",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/chatrecall_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "chat recall, which searches other conversations",
            },
            Site {
                file: "crates/biorouter/src/knowledge/conversation_ingest.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`readable`, the gate on ingesting a conversation into a knowledge base",
            },
            Site {
                file: "crates/biorouter/src/dictation/bias.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`bias_set` (PR-14, DD-36): which dictionary rows a dictation may use, \
                       a row's tier read as a classification against the reach its target \
                       and its caller's standing give",
            },
            Site {
                file: "crates/biorouter/src/dictation/history.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`agent_reads_dictation` (DD-100, Gate D's rule): whether a history entry \
                       may reach the model of a tool call, an entry's tier read as a \
                       classification against the call's ADMITTED capability, asked only when \
                       that sample enforced the tiers, never the master switch or the slot \
                       read again",
            },
            Site {
                file: "crates/biorouter/src/memory/digest.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`current`, the approved-memory digest for the model's MOIM: the \
                       recipient's sampled capability must permit the source's current tier \
                       before the draft can become a candidate. Plus its import",
            },
            Site {
                file: "crates/biorouter/src/memory/promote.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`draft_tier_allowed` prevents automatic drafting from sending a \
                       stored private transcript to a public provider even when the \
                       alternate-provider gate is disabled",
            },
            Site {
                file: VISIBILITY,
                counts: c(3, 0, 1),
                kind: SiteKind::Guard,
                what: "`may_read`, `may_write` and `appears_in_list` are each defined as VIS \
                       (plus lineage, for write), and the `use super::` that brings it in",
            },
        ],
    },
    Guard {
        ident: "bias_set",
        defined_in: "crates/biorouter/src/dictation/bias.rs",
        decides: "which dictionary rows a dictation may use (PR-14, DD-36): the one value the \
                  token prompt, the decoder bonus, the aliases, the exact keys and the fuzzy \
                  matcher all read, filtered by tier through `visible_to` and by institution \
                  through the extension gate",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/dictation/frontend.rs",
                counts: c(2, 0, 1),
                kind: SiteKind::Guard,
                what: "terminal front ends use the shared bias set for a session recording and to admit an observed row",
            },
            Site {
                file: "crates/biorouter-cli/src/commands/dictate.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`biorouter dictate`: the dictionary set for this recording, after \
                       the terminal's DD-77 standing or the person's private terms answer \
                       sets its target and standing, and the `use` that brings it in",
            },
            Site {
                file: "crates/biorouter-cli/src/commands/transcribe.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`biorouter transcribe`, with the target and standing of DD-77's terminal \
                       rule, and the `use` that brings it in",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`POST /dictionary/observations` (PR-16, P-16): whether a private row's \
                       institutions all admit the chat's model, asked of that one row through \
                       the bias set itself so the rule has no second spelling, and the `use` \
                       that brings it in",
            },
            Site {
                file: "crates/biorouter/src/dictation/mod.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Guard,
                what: "the `pub use` re-export",
            },
        ],
    },
    // PERF-1: the daemon's dictation stream stopped calling `bias_set` and asks the
    // daemon's `DictionaryCache` instead, which runs the same predicate for every request
    // and serves a kept set only when that request's own decision admitted exactly its
    // rows. The stream's row moved here from `bias_set`'s, so the census still sees the
    // stream ask a guard, and fails if it stops.
    Guard {
        ident: "bias_request",
        defined_in: "crates/biorouter/src/dictation/bias.rs",
        decides: "which dictionary rows a daemon's dictation may use (PERF-1, DD-36): \
                  `bias_set`'s predicate, run in full for every request, with the rows it \
                  admitted found in the daemon's `DictionaryCache` instead of copied again",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter-server/src/routes/dictation.rs",
            counts: c(1, 0, 0),
            kind: SiteKind::Guard,
            what: "`POST /dictation/streams` (PR-15, PERF-1), with the target the daemon \
                   decided and `dictation_standing`, built off the path from stop to text",
        }],
    },
    Guard {
        ident: "chat_reach",
        defined_in: "crates/biorouter/src/dictation/target.rs",
        decides: "whether a chat is private, from its stored tier and its live agent's \
                  bound model (DD-30): the one answer the dictation stream target, the \
                  observation stamp, the extractor stamp and the history stamp's chat \
                  target (DD-96) share, a bias target counting `Unknown` as public and a \
                  stamp as private",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/dictation/frontend.rs",
                counts: c(2, 0, 2),
                kind: SiteKind::Guard,
                what: "terminal adds and observations use the session's stored tier and live model to stamp a row",
            },
            Site {
                file: "crates/biorouter-cli/src/dictation/history_record.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`chat_target` (DD-96): the terminal's history entry for a dictation into \
                       a chat, its reach from the chat's stored tier and its live model, so \
                       `history_stamp` reads a chat on a private model as private even before \
                       its first turn ratchets the row; plus the `use` that brings it in",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "Stream target admission and recording revalidation resolve reach from the \
                       gated stored session tier and its live model.",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictionary.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`read_chat` (PR-16): the stamp of an observation and of an add's origin \
                       chat, as a stamp reads it (Private unless Public), after \
                       `session_reach` admitted the caller",
            },
            Site {
                file: "crates/biorouter/src/dictation/extractor.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`stamp_tier` (PR-24, DD-57): the chat extractor's stamp, over the \
                       chat's stored tier and the provider its turn pinned, as a stamp reads \
                       it (Private unless Public)",
            },
            Site {
                file: "crates/biorouter/src/dictation/mod.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Guard,
                what: "the `pub use` re-export",
            },
        ],
    },
    // DD-96 and DD-100: the two privacy decisions of the dictation history in the core
    // crate. Curated rows, since `dictation/history.rs` is not a complete module: its other
    // public functions (`history_dir`, `open_history`) are places, not decisions, and
    // `dictation_history_readers.rs` holds which files may open them.
    Guard {
        ident: "history_stamp",
        defined_in: "crates/biorouter/src/dictation/history.rs",
        decides: "the tier and institutions a finished dictation is kept with (DD-96, 6.3 of \
                  the history design): private unless the person turned on public by default \
                  and the dictation used no private term and went into a public chat, a public \
                  new chat or no chat; a private entry's institutions the union of its chat's \
                  and its private rows', unknown failing toward a model on this computer only \
                  (P-16)",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/dictation/history_record.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`record_in`, the terminal's one recorder (`biorouter dictate` and the \
                       terminal front ends, never `transcribe` or `--no-history`), over the \
                       destination `chat_target` read and the private rows of the recording's \
                       own bias set; plus the `use` that brings it in",
            },
            Site {
                file: "crates/biorouter-server/src/routes/dictation.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`record_history`, once per stream a person started, over the target \
                       `stream_target` decided after `session_reach` and the private rows of \
                       the stream's own bias set, with the person's switches and the managed \
                       `history` key read at the moment the entry is written. ⚠ Exactly two \
                       files, the daemon's and the terminal's: a third caller is a door that \
                       keeps text with a tier of its own choosing",
            },
        ],
    },
    Guard {
        ident: "agent_reads_dictation",
        defined_in: "crates/biorouter/src/dictation/history.rs",
        decides: "whether one dictation history entry may reach the model of a tool call \
                  (DD-100, P-18's one exception): Gate D's rule on the call's admitted \
                  `CallCapability`, then P-16's institution rule through the same \
                  capability's DR-26 check, one allowlist per stored institution",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter/src/agents/dictionary_extension.rs",
            counts: c(1, 0, 0),
            kind: SiteKind::Guard,
            what: "`search_dictations_in`, the `visible` closure built once per call from \
                   `meta.capability` and handed to both the store's search, which applies it \
                   BEFORE the limit, and `resume_point`, which reads a cursor naming an \
                   entry this call may not see as one naming none. One call site for both, \
                   deliberately: a page and its cursor judged by two predicates is how a \
                   withheld entry becomes a paging oracle",
        }],
    },
    Guard {
        ident: "assert_alt_provider_matches_session",
        defined_in: "crates/biorouter/src/privacy/alt_provider.rs",
        decides: "Gate H's exact-tier check: whether an alternate provider may process a source \
                  session for a knowledge ingest or a memory suggestion",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/knowledge_tool.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`build_model_ref_provider`, the ONE Gate H site both knowledge paths \
                       share — `platform__ingest_source`'s `model` argument (a provider name \
                       the MODEL wrote) and a base's stored `default_model` on a scheduled \
                       digest. Its laxer sibling `assert_alt_provider_allowed` is what used to \
                       be here, and it refuses only the DOWNWARD choice: the tier that comes \
                       back becomes `caller_capability`, crosses to `caller_is_private` and \
                       lands in `knowledge::tier::raise_unlocked`, a permanent monotone \
                       ratchet — so the upward choice Gate A calls harmless let a PUBLIC chat \
                       privatise its own base for good and then be refused at every KB read \
                       choke point. If this row ever reads ZERO calls, that hole is open again \
                       and no behavioural test elsewhere will say so, because the sibling \
                       predicate is still correct for the two paths that keep it",
            },
            Site {
                file: "crates/biorouter/src/memory/promote.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`admitted_source`, which uses the source session's current tier to \
                       gate the memory suggestion provider before reading the transcript, \
                       then rechecks admission before sending it and before using the reply",
            },
            Site {
                file: "crates/biorouter/src/privacy/mod.rs",
                counts: c(0, 0, 1),
                kind: SiteKind::Guard,
                what: "the `pub use` beside its sibling's, so `crate::privacy::` is the one \
                       path both halves of Gate H are called through",
            },
        ],
    },
    Guard {
        ident: "assert_alt_tier_allowed",
        defined_in: "crates/biorouter/src/privacy/alt_provider.rs",
        decides: "Gate H's downward half for an alternate model that is not a `Provider`: whether \
                  a decision model of a declared tier may read a session of this classification, \
                  with the master switch as the caller sampled it",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter/src/decision/service.rs",
            counts: c(1, 0, 1),
            kind: SiteKind::Guard,
            what: "`privacy_allows`, the one place every decision is gated, plus its import. Every \
                   decision path goes through `DecisionService` (a monitor's window, the `decide` \
                   tool's chunks, a phase gate's hand-off, a decision chat, `POST \
                   /decisions/decide` and the CLI), and the service asks `privacy_allows` before \
                   anything is sent: for the model a batch resolved, again per chunk on the \
                   classification as it stands then (a chat raised mid-batch stops reaching a \
                   public model at the next chunk), for each candidate of an automatic choice, \
                   and for the advisory `unavailableReason` of `GET /decisions/models`. If this \
                   row ever reads ZERO calls, a private chat's text can reach a public decision \
                   model and no route test will say so, because each one drives a fake source",
        }],
    },
    Guard {
        ident: "bind_allowed",
        defined_in: "crates/biorouter/src/privacy/mod.rs",
        decides: "Gate A: whether a provider of tier P may be bound to a session classified T",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-cli/src/session/builder.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "the CLI's session builder",
            },
            Site {
                file: "crates/biorouter/src/agents/agent.rs",
                counts: c(4, 0, 0),
                kind: SiteKind::Guard,
                what: "`Agent::update_provider` and the turn barrier, the reason a public \
                       caller cannot use `workspace_set_tools`' provider switch to read a \
                       private chat",
            },
            Site {
                file: "crates/biorouter/src/agents/cache_keepalive.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Gate B' on each transcript replay, using the chat row's current \
                       classification and the actual provider in its slot",
            },
            Site {
                file: "crates/biorouter/src/context_mgmt/mod.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Gate B' on a background summary: `run_eager_compaction` reads the chat \
                       row's classification again after the messages it is about to send",
            },
            Site {
                file: "crates/biorouter/src/agents/background_tool_job.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`admissible_chat` uses the imported tier predicate when establishing \
                       enforced job reach and when revalidating it for retries, status, result \
                       reads and cancellation. Affiliation compatibility is checked alongside it.",
            },
            Site {
                file: "crates/biorouter/src/privacy/alt_provider.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "the alternate-provider path, plus its import",
            },
            Site {
                file: "crates/biorouter/src/privacy/mod.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`SessionClassification::bind_allowed`'s inherent-method form, plus \
                       `tool_bind_allowed` — the model-facing predicate — which COMPOSES this \
                       one rather than re-spelling its cells. The second call is deliberate and \
                       is the point of that predicate's shape: `tool_bind_allowed` is Gate A's \
                       rule AND DR-16's, and if it restated Gate A's half instead of calling it, \
                       the two would be free to drift and this census would see only one of \
                       them. Its own row is below",
            },
            Site {
                file: "crates/biorouter/src/workflow/privacy.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "workflow execution, plus its import",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`workspace_set_tools`' pre-flight (QA finding F4): asked BEFORE the \
                       always-confirm card, so a provider switch this bind would refuse is \
                       refused before the user is asked to approve it, instead of after. It \
                       is a pre-flight, not the gate — `Agent::update_provider`'s conditional \
                       `WHERE` still decides when the change is applied — and it asks this \
                       predicate by name rather than re-spelling it, only when the write gate \
                       resolved a classification (i.e. under enforcement). \
                       ⚠ It is ALSO the only privacy check on this tool's provider bind at \
                       the dispatch boundaries no inspector reaches — an `execute_code` \
                       script's inner call and `POST /agent/call_tool` both go straight to \
                       `ExtensionManager::dispatch_tool_call`, so the always-confirm card \
                       named above does not run for either. Do not weaken this on the \
                       reasoning that a card backs it up: for two of its callers, nothing does",
            },
        ],
    },
    Guard {
        ident: "tool_bind_allowed",
        defined_in: "crates/biorouter/src/privacy/mod.rs",
        decides: "Gate A's rule PLUS DR-16's, for the surface a MODEL asks the bind on: it may \
                  LOWER a conversation's capability, never RAISE it",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`workspace_set_tools`' pre-flight, beside its `bind_allowed` sibling and \
                       after it, so the more specific refusal owns the downward case. \
                       `bind_allowed` permits every bind onto a public conversation (Gate A \
                       refuses only the downward one), which let a public-tier model hand any \
                       conversation it could write to a private provider — Private capability, \
                       and a permanent ratchet of that conversation's stored `privacy_tier` on \
                       its next turn. If this row ever reads ZERO calls, that hole is open \
                       again and no behavioural test elsewhere will say so, because the \
                       predicate itself is still correct",
            },
            Site {
                file: "crates/biorouter/src/privacy/alt_provider.rs",
                counts: c(1, 0, 1),
                kind: SiteKind::Guard,
                what: "`assert_alt_provider_matches_session`, Gate H's ratcheting half, plus \
                       its import. ⚠ This row is why the sibling row above no longer claims to \
                       be this predicate's only caller: DR-16's rule now has TWO model-facing \
                       surfaces, a bind (`workspace_set_tools`' provider switch) and a \
                       construction that binds nothing (a knowledge ingest's `model` argument, \
                       whose tier ratchets a knowledge base instead of a session). Both CALL \
                       this predicate rather than re-spelling `is_private() == is_private()`, \
                       so the two can never answer the raise cell differently. A new site that \
                       inlines the comparison would satisfy every behavioural test and be \
                       invisible here, which is exactly the drift this census exists to see",
            },
        ],
    },
    Guard {
        ident: "privacy_refusal",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "composes the refusal a tier gate returns: the one sentence every gate uses, \
                  so a hand-rolled comparison is visible in review",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/agent.rs",
                counts: c(0, 7, 0),
                kind: SiteKind::Unrelated,
                what: "a LOCAL VARIABLE named `privacy_refusal` in the turn barrier. The second \
                       standing proof that a name match is not a call site. The count went 4 -> 5 \
                       when Gate B began stating what every turn runs on: the frame is built only \
                       for a turn that is not being refused, so the local is read once more; \
                       and 5 -> 7 when it began ending a turn that may run only as a public one \
                       on a chat whose model is now private (read once, set once). Still \
                       ZERO calls — the guard function itself gained no caller here",
            },
            Site {
                file: "crates/biorouter/src/agents/extension_manager.rs",
                counts: c(3, 0, 0),
                kind: SiteKind::Guard,
                what: "Gate E's two filters (the tool list and the extension listing), which \
                       only ask whether to hide and compose no sentence. It was FOUR until the \
                       2026-09-10 test drive's finding M18: the fourth was \
                       `assert_extension_reachable`, the one gate that reads an unknown name \
                       as Private, where this function's flat sentence asserted a privateness \
                       the gate had not established. That call now goes to \
                       `private_or_absent_refusal`, tracked in its own row. Moving it back \
                       would put the false claim back. It was THREE until DR-33: Gate C's \
                       dispatch refusal moved onto `privacy_refusal_explained`, so a chat made \
                       public by a decision model is told why instead of to switch models. It \
                       is THREE again since Models PR 4: `cross_affiliation_preview` asks it, \
                       as Gate E does, only to leave out the extensions a model of the \
                       previewed tier would not see, and composes no sentence",
            },
            Site {
                file: "crates/biorouter/src/agents/subagent_tool.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "subagent spawn",
            },
            Site {
                file: "crates/biorouter/src/privacy/refusal.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`privacy_refusal_explained` (DR-33), which is this function plus the \
                       decision-model sentence; `extension_enable_refusal`'s tier arm reaches it \
                       through that, so it is still the enable doors' one ask. \
                       `workspace_extension.rs` used to ask it directly and \
                       `extension_manager_extension.rs` hand-wrote the same rule in its own \
                       words; both now go through the shared gate, which is what fixed the \
                       clause order the two copies disagreed about",
            },
        ],
    },
    Guard {
        ident: "privacy_refusal_explained",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "DR-33 (design §3.9): `privacy_refusal`'s rule, unchanged, with the sentence \
                  naming the decision model when the sampled capability says one made the chat \
                  public, or (issue #56) saying the chat's new private model takes effect from \
                  the next message when the person switched it while the turn ran. It decides \
                  nothing of its own; it exists so no gate re-spells the rule to pick its words",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/extension_manager.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Gate C, `authorize_dispatch_boundaries`: the one refusal a model reads \
                       when a chat reaches for a private extension at dispatch. The words are \
                       read off the slot only when the sample says a decision model lowered it \
                       and the extension is private, which is exactly the refusal path. Gate \
                       E's two filters stay on `privacy_refusal`: they hide and say nothing",
            },
            Site {
                file: "crates/biorouter/src/privacy/refusal.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`extension_enable_refusal`'s tier arm",
            },
        ],
    },
    Guard {
        ident: "extension_enable_refusal",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "whether an extension may be ENABLED: the tier arm, then the affiliation arm, \
                  then #42's operator pin: one clause order, shared by every agent-facing \
                  enable door, with both privacy arms above the one arm that speaks about this \
                  machine",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter/src/agents/code_execution_extension/watch/durable.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "Cold watch restore checks the exact saved supplier configuration and \
                       the current matching operator entry before opening an extension, \
                       with no saved grant or proof override. A live watch uses its existing \
                       extension and the ordinary dispatch gates",
            },
            Site {
                file: "crates/biorouter/src/agents/extension_manager_extension.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "#117's marketplace install tool, which gates the ATTACH rather than \
                       the install. Installing writes bytes to disk and is not an enable, \
                       so a refusal must still leave the package correctly installed. The \
                       manager's ordinary enable door uses the stricter \
                       `extension_manager_enable_refusal`, tracked in the next row. \
                       TWO calls, and the second is not redundant: the first asks with the \
                       REGISTRY's name, which is all that is known before the download, and \
                       the registry's name and the installed one demonstrably differ in \
                       production (SPOKEAgent advertises `spokeagent-0.4.1` and installs as \
                       `spokeagent`). The second is a `guard_attach` closure asking the same \
                       gate again with the manifest's real name, at the only point it is \
                       knowable. Deleting either leaves a name the gate was never asked about",
            },
            Site {
                file: "crates/biorouter/src/agents/workspace_extension.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`refuse_gated_extension_enable`, which both workspace enable doors \
                       reach: `workspace_set_tools {add_extensions}` and `workspace_open \
                       {new:{extensions}}`. It renders the refusal as a `String` and decides \
                       nothing",
            },
            Site {
                file: "crates/biorouter/src/agents/subagent_tool.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`resolve_child_extension_changes`, the spawn tool's `add_extensions`: \
                       giving a subagent an extension its chat does not hold is an enable, \
                       judged on the capability the spawning call was admitted on. ONE call \
                       inside a closure, asked by name before the lookup (the tier and \
                       affiliation arms, so an installed private extension and an unknown \
                       name answer a public chat alike), again with the entry (#42's pin), \
                       and per entry to list what may be added. The child's own tier still \
                       filters the result in `judge_child`",
            },
        ],
    },
    Guard {
        ident: "extension_manager_enable_refusal",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "whether Extension Manager may attach an extension: the shared enable rule \
                  plus an absolute public-to-private boundary and the narrow proof-backed \
                  override for a public extension's persisted operator pin",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter/src/agents/extension_manager_extension.rs",
            counts: c(2, 0, 0),
            kind: SiteKind::Guard,
            what: "TWO callers, both deliberate. (1) `check_enable_allowed_impl`, shared by \
                   the ordinary manager enable path and its proof-backed retry after a user \
                   approval. (2) `remove_extension`'s preflight, which reuses this guard so \
                   an uninstall is bound by the SAME tier and affiliation arms as an enable \
                   — a public caller must not be able to uninstall a private extension it \
                   may not even see. It passes `persisted: false, user_granted: false` on \
                   purpose: those two arms exist to refuse re-enabling what an operator \
                   pinned OFF, which is an argument about turning something on and does not \
                   apply in the removal direction.",
        }],
    },
    Guard {
        ident: "private_or_absent_refusal",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "the sentence Gate C' returns — the resource and prompt surface, whose \
                  unknown-name default is Private, so its refusal must cover BOTH a private \
                  extension and a name that is not installed and must not tell the two apart",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter/src/agents/extension_manager.rs",
            counts: c(1, 0, 0),
            kind: SiteKind::Guard,
            what: "`reachability_refusal`, the ONE caller and deliberately so — the decision \
                   `assert_extension_reachable` (and, through `manageability_refusal`, \
                   `assert_extension_manageable` and `workspace_set_tools`' pre-flight) \
                   asks, split out of the method in F4 so a caller with no manager asks it \
                   rather than re-spelling it. Every other tier gate resolves its extension \
                   from an installed record before it refuses, so `privacy_refusal`'s flat \
                   statement is a fact there and the better thing to hand a model. A second \
                   caller of this one would be a gate hedging about an extension it can see",
        }],
    },
    Guard {
        ident: "tier_refuses",
        defined_in: "crates/biorouter/src/privacy/refusal.rs",
        decides: "the boolean under `privacy_refusal`: private extension, non-private caller. \
                  One rule, three renderings: the model's sentence, the typed HTTP body, and a \
                  bare `if`",
        status: Status::Wired,
        sites: &[
            Site {
                file: "crates/biorouter-server/src/routes/agent.rs",
                counts: c(1, 0, 0),
                kind: SiteKind::Guard,
                what: "`POST /agent/add_extension`, the USER's enable door. It cannot call \
                       `extension_enable_refusal` (its refusal is the typed \
                       `PrivateExtensionOverHttp` body, and a user proceeds past the other two \
                       arms), so it asks the predicate instead of re-typing it, which is what \
                       it did until this seam was closed",
            },
            Site {
                file: "crates/biorouter/src/privacy/refusal.rs",
                counts: c(2, 0, 0),
                kind: SiteKind::Guard,
                what: "`privacy_refusal` and `private_or_absent_refusal`, which are this \
                       predicate plus the two sentences the model reads. TWO renderings and \
                       one rule is the whole point of the split: the gate that resolved the \
                       extension states it is private, the gate that read an unknown name as \
                       Private states the disjunction, and neither re-derives WHEN to refuse",
            },
        ],
    },
    Guard {
        ident: "grant_needs_system_authentication",
        defined_in: "crates/biorouter/src/privacy/mixing.rs",
        decides: "whether granting a mixing exception must cost an OS authentication (Strict \
                  raises the price of a yes)",
        status: Status::Unwired(
            "OPERATOR DECISION OUTSTANDING, and the smallest of the three. The production \
             grant route re-derives the same rule inline (`routes/agent.rs`: `if policy != \
             MixingPolicy::Strict { return Ok(()); }`) instead of asking the predicate. The \
             two agree today. That is the 'one table becomes seven slightly-different tables' \
             shape this campaign keeps citing, and the repair is one line at the route, not a \
             new mechanism.",
        ),
        sites: &[],
    },
    Guard {
        ident: "no_wider_than",
        defined_in: "crates/biorouter/src/privacy/capability.rs",
        decides: "how far a call on a running turn reaches: the lesser of the slot sampled now \
                  and the capability the turn started with, so a model switch that lands while \
                  a turn runs widens nothing until the next turn (issue #56). The reply loop \
                  pins the provider a turn's requests run on for the whole turn, so without it \
                  a public chat switched to a private model mid-turn had private extension \
                  results sent to the public model",
        status: Status::Wired,
        sites: &[Site {
            file: "crates/biorouter/src/agents/agent.rs",
            counts: c(3, 0, 0),
            kind: SiteKind::Guard,
            what: "`Agent::capped_to_turn`, which every call on a running turn is admitted \
                   through (`sample_turn_call`: the loop's tool calls, the schedule branch, the \
                   prefetch, Gate E's roster and the spawn check; and, called directly, the two \
                   knowledge-ingest branches in `knowledge_tool.rs` and \
                   `knowledge_source_tool.rs`), and `TurnCeilings::lower`, \
                   which narrows a turn's ceiling to the slot as the loop pinned its provider. \
                   And `reply`, where a turn that may run only as a public one opens its \
                   ceiling no wider than the public sample that let it run. \
                   Losing either caller leaves every behavioural gate test green on a turn \
                   that never switches model, which is all of them but one",
        }],
    },
];

// ---------------------------------------------------------------------------
// DR-33: where a chat's decision models are folded into its tier.
// ---------------------------------------------------------------------------

/// Where `privacy::decision_axes` is COMPUTED, by qualified spelling, per
/// production file (design §7.2). `from_row` and `fold` are ordinary words
/// (`sqlx::FromRow::from_row`, `Iterator::fold`), so the guard registry above
/// cannot count them by identifier; this counts the path-qualified call, and
/// [`decision_axes_is_never_imported_by_name`] keeps a caller from dropping the
/// path to hide from it.
///
/// The fold is computed at the bind, at Gate B, after an admitted lowering and
/// at spawn; everything else only explains or predicts. `agent.rs` has one site
/// because all three of its moments go through `install_bound_provider`. Pin
/// the measured count per file; a later addition must argue for itself here.
const DECISION_AXES_SITES: &[(&str, &str, usize, &str)] = &[
    (
        "decision_axes::from_row(",
        "crates/biorouter/src/agents/agent.rs",
        2,
        "`install_bound_provider`, the slot's one writer: the bind, Gate B's refresh and \
         `lower_decision_axes` all reach the fold through it; and `provider_for_crew_grant`, a \
         judgment that installs nothing: a chat with no model bound is judged for a Crew grant \
         by its stored model folded with its row's decision models, as its slot would be \
         (coding-agent parity, CP-1)",
    ),
    (
        "decision_axes::fold(",
        "crates/biorouter/src/agents/subagent_tool.rs",
        1,
        "spawn (design §3.4): the child's effective tier, its model folded with the public \
         ceiling it is about to be stamped with, which R4/DR-19/DR-31 and the extension filter \
         read. The same fold the child's slot computes from its row once the ceiling lands",
    ),
    (
        "decision_axes::from_row(",
        "crates/biorouter/src/decision/service.rs",
        1,
        "a prediction that installs nothing: `DecisionSession::with_row_tier_context` reads \
         whether the stored row's decision models lower it now, so a picker row and a save's \
         usability check can say what the save does (design §3.2, §5)",
    ),
    (
        "decision_axes::from_row(",
        "crates/biorouter-cli/src/session/output.rs",
        1,
        "explains, installs nothing: `decision_privacy_reason`, the terminal banner's and the \
         TUI header's \"public because monitor … uses joey-1 · Baseten\" (design §5), from the \
         stored row with the agent's own bound model",
    ),
    (
        "decision_axes::from_row(",
        "crates/biorouter-server/src/routes/session.rs",
        1,
        "explains, installs nothing: `GET /sessions/{id}`'s `privacyBasis`, the decision model \
         that made the chat public, from the stored row with the bound model's tier (design §5), \
         so no renderer recomputes the fold",
    ),
    (
        "decision_axes::from_row(",
        "crates/biorouter/src/privacy/next_turn.rs",
        1,
        "a prediction that installs nothing: `next_turn_is_public`, whether a chat's stored \
         decision models or its subagent ceiling make its next turn public whatever its model, \
         asked before a caller that can reach only public work writes to it or starts a turn in \
         it. From the row, because a slot takes the row's decision models only as a turn starts",
    ),
];

fn qualified_counts(tree: &Tree, needle: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (rel, lines) in &tree.production {
        if rel.ends_with("privacy/decision_axes.rs") {
            continue;
        }
        let hits: usize = lines.iter().map(|(_, t)| t.matches(needle).count()).sum();
        if hits > 0 {
            out.insert(rel.clone(), hits);
        }
    }
    out
}

#[test]
fn decision_axes_are_computed_only_where_this_census_says() {
    let tree = scan_tree();
    for needle in ["decision_axes::from_row(", "decision_axes::fold("] {
        let measured = qualified_counts(&tree, needle);
        let declared: BTreeMap<String, usize> = DECISION_AXES_SITES
            .iter()
            .filter(|(n, ..)| *n == needle)
            .map(|(_, file, count, _)| (file.to_string(), *count))
            .collect();
        assert_eq!(
            measured, declared,
            "the places a chat's decision models are folded into its tier changed for \
             `{needle}`. Add or grow a row in DECISION_AXES_SITES saying what the new site is \
             (a bind, Gate B, a lowering, a spawn, or a prediction that installs nothing)"
        );
    }
}

/// The census above counts the qualified spelling. A `use` that names
/// `from_row` or `fold` out of `decision_axes` would let a caller write the bare
/// word and vanish from it.
#[test]
fn decision_axes_is_never_imported_by_name() {
    let tree = scan_tree();
    let word = regex::Regex::new(r"\b(from_row|fold)\b").unwrap();
    let mut offenders = Vec::new();
    for (rel, lines) in &tree.production {
        // A `use` of `decision_axes` may span lines; follow it to its `;`.
        let mut in_axes_use = false;
        for (ln, text) in lines {
            let t = text.trim_start();
            if (t.starts_with("use ") || t.starts_with("pub use ")) && t.contains("decision_axes") {
                in_axes_use = true;
            }
            if in_axes_use && word.is_match(t) {
                offenders.push(format!("{rel}:{ln}: {}", t.trim()));
            }
            if in_axes_use && t.contains(';') {
                in_axes_use = false;
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "`decision_axes::from_row` / `fold` imported by name: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------
// Model setup and Settings at the doors (agent-settings PR W).
// ---------------------------------------------------------------------------

/// The `person_tools` functions a door asks before it attaches an extension it
/// was handed: each matches Model setup's and Settings' own platform clients by
/// identity and leaves a person's own extension keyed `models` or `settings`
/// alone.
const PERSON_TOOLS_CONSULTS: &[&str] = &[
    "attach_refusal",
    "attach_refused_capability",
    "attach_refused_capability_among",
    "capability_of_client",
    "leaves_to_persons_own",
    "names_capability",
];

/// A production function that names `is_dictionary_name`, with how often, and
/// what it asks so that Model setup and Settings are kept out at the same door.
struct DictionaryDoor {
    file: &'static str,
    /// The enclosing `fn`.
    function: &'static str,
    /// How often the function names `is_dictionary_name`.
    sites: usize,
    /// What it asks, and how often: one of [`PERSON_TOOLS_CONSULTS`], counted
    /// only where it is spelled through `person_tools::`, or a helper of the same
    /// file whose own body asks one of them.
    asks: (&'static str, usize),
}

/// Every production use of `is_dictionary_name`, function by function. The
/// counts are exact, so each of these fails the census until a row says so: a
/// new site in a function already listed, a new function, and a door whose ask
/// was removed, even while another door of the same file still asks.
const DICTIONARY_DOORS: &[DictionaryDoor] = &[
    // `workspace_set_tools {add_extensions}`.
    DictionaryDoor {
        file: "crates/biorouter/src/agents/workspace_extension.rs",
        function: "resolve_added_extensions",
        sites: 1,
        asks: ("attach_refusal", 1),
    },
    // `workspace_open {new: {extensions}}`.
    DictionaryDoor {
        file: "crates/biorouter/src/agents/workspace_extension.rs",
        function: "refuse_gated_new_session_extensions",
        sites: 1,
        asks: ("attach_refusal", 1),
    },
    // A spawn. Its first site refuses the name in `add_extensions`, its second leaves it out of
    // the list of what could be added; `remove_extensions` asks as well.
    DictionaryDoor {
        file: "crates/biorouter/src/agents/subagent_tool.rs",
        function: "resolve_child_extension_changes",
        sites: 2,
        asks: ("self_managed_capability", 3),
    },
    // `WorkspaceServices::start_session`.
    DictionaryDoor {
        file: "crates/biorouter-server/src/workspace/services.rs",
        function: "requested_extensions",
        sites: 1,
        asks: ("attach_refused_capability_among", 1),
    },
    // `POST /agent/start`.
    DictionaryDoor {
        file: "crates/biorouter-server/src/routes/agent.rs",
        function: "start_new_chat",
        sites: 1,
        asks: ("unproven_person_capability_start", 1),
    },
    // `POST /agent/add_extension`.
    DictionaryDoor {
        file: "crates/biorouter-server/src/routes/agent.rs",
        function: "agent_add_extension",
        sites: 1,
        asks: ("unproven_person_capability_attach", 1),
    },
    // ACP's WebSocket server.
    DictionaryDoor {
        file: "crates/biorouter-acp/src/server.rs",
        function: "run_ws",
        sites: 1,
        asks: ("capability_of_client", 1),
    },
];

/// Production functions that name `is_dictionary_name` and are not a door, each
/// with the reason it consults no `person_tools` refusal.
const DICTIONARY_NAME_NOT_A_DOOR: &[(&str, &str, usize, &str)] = &[(
    "crates/biorouter/src/dictation/activation.rs",
    "is_dictionary_name",
    1,
    "defines `is_dictionary_name`; it attaches nothing to a chat, so it has no person capability \
     to refuse",
)];

/// How often `text` names `ident`, called or not.
fn times_named(text: &str, ident: &str) -> usize {
    let (calls, refs) = occurrences(text, ident);
    calls + refs
}

/// How often `body` asks `consult` (one of [`PERSON_TOOLS_CONSULTS`]), counting
/// only the spelling through `person_tools::`, so a local variable that happens
/// to be called `attach_refusal` (one exists) cannot stand in for the call.
fn person_tools_asks(body: &str, consult: &str) -> usize {
    body.split("person_tools::")
        .skip(1)
        .filter(|after| {
            after
                .strip_prefix(consult)
                .is_some_and(|rest| !rest.starts_with(is_word))
        })
        .count()
}

/// Whether `body` asks any of [`PERSON_TOOLS_CONSULTS`].
fn asks_person_tools(body: &str) -> bool {
    PERSON_TOOLS_CONSULTS
        .iter()
        .any(|consult| person_tools_asks(body, consult) > 0)
}

/// [`function_text`] of `fn name`, whether or not it has generics.
fn named_function_text(tree: &Tree, rel: &str, name: &str) -> String {
    let plain = format!("fn {name}(");
    let generic = format!("fn {name}<");
    let has_generics = tree
        .production
        .get(rel)
        .is_some_and(|lines| lines.iter().any(|(_, t)| t.contains(&generic)));
    function_text(tree, rel, if has_generics { &generic } else { &plain })
}

/// Why `door` does not keep Model setup and Settings out as its row says, or
/// `None`.
fn door_fault(tree: &Tree, door: &DictionaryDoor) -> Option<String> {
    let body = named_function_text(tree, door.file, door.function);
    let (ask, times) = door.asks;
    let direct = PERSON_TOOLS_CONSULTS.contains(&ask);
    let found = if direct {
        person_tools_asks(&body, ask)
    } else {
        times_named(&body, ask)
    };
    if found != times {
        return Some(format!(
            "{} `{}` asks `{ask}` {found} time(s), its row says {times}",
            door.file, door.function
        ));
    }
    if found == 0 || (!direct && !asks_person_tools(&named_function_text(tree, door.file, ask))) {
        return Some(format!(
            "{} `{}` asks `{ask}`, which asks nothing of `person_tools`",
            door.file, door.function
        ));
    }
    None
}

/// Every door that keeps the dictionary out of a chat it was not switched on in
/// (`is_dictionary_name`) also keeps Model setup and Settings out, by asking
/// `person_tools` (design "Doors that could attach it to another chat"). The
/// dictionary and the two person capabilities reach a chat by the same doors,
/// so a new door written from a dictionary door's shape fails here until it
/// asks `person_tools` as well, or until a row says why it is not a door.
///
/// Door by door, never file by file: `routes/agent.rs`, `workspace_extension.rs`
/// and `subagent_tool.rs` hold several doors each, and one that asks says
/// nothing about the one beside it.
#[test]
fn every_door_that_refuses_the_dictionary_also_asks_person_tools() {
    let tree = scan_tree();
    let mut measured: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (rel, lines) in &tree.production {
        let mut function = String::from("(outside a function)");
        for (_, text) in lines {
            if let Some(opened) = opened_fn(text) {
                function = opened;
            }
            let sites = times_named(text, "is_dictionary_name");
            if sites > 0 {
                *measured.entry((rel.clone(), function.clone())).or_default() += sites;
            }
        }
    }
    let declared: BTreeMap<(String, String), usize> = DICTIONARY_DOORS
        .iter()
        .map(|door| (door.file, door.function, door.sites))
        .chain(
            DICTIONARY_NAME_NOT_A_DOOR
                .iter()
                .map(|(file, function, sites, _)| (*file, *function, *sites)),
        )
        .map(|(file, function, sites)| ((file.to_string(), function.to_string()), sites))
        .collect();
    assert_eq!(
        measured, declared,
        "the production uses of `is_dictionary_name` changed. A function that keeps the \
         dictionary out of a chat keeps Model setup and Settings out beside it: ask \
         `person_tools` there (one of {PERSON_TOOLS_CONSULTS:?}, spelled through \
         `person_tools::`, or a helper of the file that does) for each site and give it a row in \
         DICTIONARY_DOORS, or a row in DICTIONARY_NAME_NOT_A_DOOR saying why it is not a door"
    );
    let faults: Vec<String> = DICTIONARY_DOORS
        .iter()
        .filter_map(|door| door_fault(&tree, door))
        .collect();
    assert!(
        faults.is_empty(),
        "these doors keep the dictionary out of a chat but not Model setup and Settings as \
         DICTIONARY_DOORS says they do: {faults:#?}"
    );
}

/// The instrument, on code it must catch: in a file with two doors, the one that
/// stopped asking is named while the other still asks.
#[test]
fn the_dictionary_door_census_catches_one_silent_door_of_several() {
    let source = "\
fn first(name: &str) -> bool {
    is_dictionary_name(name) || crate::agents::person_tools::attach_refusal(name).is_some()
}
fn second(name: &str) -> bool {
    let attach_refusal = is_dictionary_name(name);
    attach_refusal
}
fn third(name: &str) -> bool {
    is_dictionary_name(name) || helper(name)
}
fn helper<T>(name: T) -> bool {
    false
}
fn fourth(name: &str) -> bool {
    is_dictionary_name(name) || asking(name)
}
fn asking(name: &str) -> bool {
    crate::agents::person_tools::attach_refused_capability_among(name, []).is_some()
}
";
    let tree = Tree {
        production: BTreeMap::from([(
            "doors.rs".to_string(),
            source
                .lines()
                .enumerate()
                .map(|(index, text)| (index + 1, text.to_string()))
                .collect(),
        )]),
        excluded_text: String::new(),
    };
    let fault = |function, asks| {
        door_fault(
            &tree,
            &DictionaryDoor {
                file: "doors.rs",
                function,
                sites: 1,
                asks,
            },
        )
    };
    assert_eq!(fault("first", ("attach_refusal", 1)), None);
    assert!(
        fault("first", ("attach_refusal", 2)).is_some(),
        "a second ask"
    );
    assert!(
        fault("second", ("attach_refusal", 1)).is_some(),
        "a local of the consult's name is not the call"
    );
    assert!(
        fault("third", ("helper", 1)).is_some(),
        "a helper that asks nothing"
    );
    assert_eq!(fault("fourth", ("asking", 1)), None);
    assert!(
        fault("asking", ("attach_refused_capability", 1)).is_some(),
        "a consult whose name only begins another's is not asked"
    );
}

/// The method calls that attach an extension to an agent, in any crate.
const ATTACH_CALLS: &[&str] = &[
    ".add_extension(",
    ".add_extension_auto_injected(",
    ".add_extension_with_origin(",
    ".add_client_extension(",
    ".add_placed(",
    ".add_client(",
    ".add_inprocess_server(",
];

/// Every place the workspace's crates attach an extension to an agent, per
/// production file, by the method call it makes. A new attaching door fails
/// here until a row says how it keeps Model setup and Settings out (they come
/// to a chat only from that chat's own switch, with the person's proof) and how
/// it leaves a person's own extension keyed `models` or `settings` alone.
const ATTACH_SITES: &[(&str, &str, usize, &str)] = &[
    // -- biorouter ----------------------------------------------------------
    (
        ".add_extension(",
        "crates/biorouter/src/agents/agent.rs",
        3,
        "`extension_resource_context`, the `/ext:` marker, after `ext_marker_attach_refusal` \
         refused the capabilities' own clients and left a person's own extension its name; \
         `load_extensions_from_session`, the chat's own saved roster, which a capability joins \
         only at the doors counted here and loses when the chat is imported \
         (`person_tools::drop_from_imported_chat`); and `Agent::add_extension` itself, which hands \
         its caller's config to the manager",
    ),
    (
        ".add_client_extension(",
        "crates/biorouter/src/agents/agent.rs",
        1,
        "Agent forwards the supplied config to the manager's client-only registration path. \
         The manager accepts only external stdio and HTTP servers, never a platform client",
    ),
    (
        ".add_placed(",
        "crates/biorouter/src/agents/extension_manager.rs",
        3,
        "The two profile placements in place_and_add keep the caller's config identity through \
         renames. add_client_extension validates the external transport and reserved names, \
         then places the literal client name without replacing an existing profile extension",
    ),
    (
        ".add_extension_auto_injected(",
        "crates/biorouter/src/agents/agent.rs",
        1,
        "`ensure_spawn_extension`, the fixed `workspace` client",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/agents/code_execution_extension/watch/durable.rs",
        1,
        "`open_saved_watch_supplier`, which reopens, without a turn, the extension a saved watch \
         polls: one HTTP server the person's configuration still enables, or the bundled client \
         that reports a transfer. No script and so no watch calls a capability's tool \
         (`person_tool_script_refusal`)",
    ),
    (
        ".add_extension_with_origin(",
        "crates/biorouter/src/agents/extension_manager.rs",
        2,
        "the manager's own `add_extension` and `add_extension_auto_injected`, whose callers are \
         counted here",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/agents/extension_manager_extension.rs",
        3,
        "`restore_staged_package` and `restore_detached_attachment`, which put back what a failed \
         deletion had just detached; and `attach_extension_to_session`, the agent's \
         `manage_extensions`, after `check_enable_allowed` refused every bundled capability \
         (`resolve_bundled_extension`, which leaves the name to a person's own extension)",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/agents/subagent_handler.rs",
        1,
        "`load_granted_extensions`, a spawn's child, whose grant `judge_child` took the \
         capabilities' own clients out of (`drop_person_only_capabilities`)",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/agents/subagent_runtime_profile.rs",
        1,
        "`restore_subagent_runtime_profile`, the grant the same child was spawned with",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/agents/workspace_extension.rs",
        1,
        "`apply_extension_changes`, whose configs come only from `resolve_added_extensions`, a row \
         of DICTIONARY_DOORS",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/extension_install/transaction.rs",
        1,
        "`attach`, the stdio server of a package just installed, never a platform client",
    ),
    (
        ".add_extension(",
        "crates/biorouter/src/scheduler.rs",
        1,
        "`execute_job`, the workflow's own list or the person's enabled set, in a scheduled run. \
         Nothing refuses the capabilities' clients here: a scheduled run is not a person's own \
         chat (`person_chat::is_persons_chat`), so `person_tools::offer` lists them no tools",
    ),
    // -- biorouter-server ---------------------------------------------------
    (
        ".add_extension(",
        "crates/biorouter-server/src/routes/agent.rs",
        2,
        "`load_settings_extension`, which loads an extension the person's configuration enables \
         into the permission settings page's own listing agent (`PERMISSION_SETTINGS_SESSION_ID`), \
         never a chat, to list its tools; and `agent_add_extension`, which refuses Model setup's and \
         Settings' own clients without the person's proof (`unproven_person_capability_attach`, \
         by `person_tools::capability_of_client`) and takes a person's own extension of any name",
    ),
    (
        ".add_extension(",
        "crates/biorouter-server/src/routes/apps.rs",
        1,
        "`arm_extensions`, whose configs come only from `resolve_manifest_extension`: an app arms \
         no platform extension outside `app_platform_tools`, so never the capabilities' clients, \
         and arms a person's own extension keyed `models` or `settings` as itself",
    ),
    (
        ".add_inprocess_server(",
        "crates/biorouter-server/src/routes/apps.rs",
        4,
        "an app's own in-process servers (`datasql`, `files` and `compute` in `add_by_level`, \
         `appcontrol` twice, `evidence`), fixed names that are never a person capability",
    ),
    (
        ".add_extension(",
        "crates/biorouter-server/src/routes/crew.rs",
        2,
        "the task-scoped `crew` platform extension, for a Crew run and for a granted chat; a \
         fixed config, never Model setup or Settings",
    ),
    // -- biorouter-acp ------------------------------------------------------
    (
        ".add_extension(",
        "crates/biorouter-acp/src/server.rs",
        1,
        "profile_agent loads --with-builtin names, which run_ws checks by capability identity \
         before building the agent (DICTIONARY_DOORS), and then the person's enabled extensions \
         as the configuration has them now. A saved chat's own list only leaves some of those or \
         their tools out, and nothing is loaded from it. The WebSocket server never loads the \
         profile",
    ),
    (
        ".add_client_extension(",
        "crates/biorouter-acp/src/server.rs",
        1,
        "open_agent handles new, load and an idle chat's next turn. It converts only external MCP transports \
         and rejects name conflicts with the profile. WebSocket clients cannot launch stdio \
         servers. The manager refuses platform clients independently of their supplied name",
    ),
    // -- biorouter-cli ------------------------------------------------------
    (
        ".add_extension(",
        "crates/biorouter-cli/src/commands/configure.rs",
        1,
        "`configure_tool_permissions_dialog`, one extension the person picked, into a hidden \
         session that runs no turn, to list its tools",
    ),
    (
        ".add_extension(",
        "crates/biorouter-cli/src/commands/web.rs",
        1,
        "`create_agent` of `biorouter web`, the extensions the person has enabled for every chat, \
         as any new chat of theirs starts with them",
    ),
    (
        ".add_extension(",
        "crates/biorouter-cli/src/session/builder.rs",
        2,
        "`offer_extension_debugging_help`, the fixed `developer` extension; and \
         `load_extensions`, what the person at the terminal has enabled, named on the command \
         line, listed in the workflow they ran or saved in the chat they resumed",
    ),
    (
        ".add_extension(",
        "crates/biorouter-cli/src/session/mod.rs",
        2,
        "`add_and_persist_extensions`, what the person types at the terminal (`/extension`, \
         `/builtin` and the flags of the same names), their own act in their own chat; and \
         `handle_input`, `/extension` calling the session's method of the same name, which ends \
         there",
    ),
    (
        ".add_client(",
        "crates/biorouter-cli/src/scenario_tests/scenario_runner.rs",
        1,
        "the scenario tests' mock client, in a module `scenario_tests/mod.rs` declares \
         `#[cfg(test)]`, which this scan cannot see from the file itself",
    ),
];

#[test]
fn every_crate_attaches_extensions_only_where_this_census_says() {
    let tree = scan_tree();
    for needle in ATTACH_CALLS {
        let mut measured = BTreeMap::new();
        for (rel, lines) in &tree.production {
            let hits: usize = lines.iter().map(|(_, t)| t.matches(needle).count()).sum();
            if hits > 0 {
                measured.insert(rel.clone(), hits);
            }
        }
        let declared: BTreeMap<String, usize> = ATTACH_SITES
            .iter()
            .filter(|(n, ..)| n == needle)
            .map(|(_, file, count, _)| (file.to_string(), *count))
            .collect();
        assert_eq!(
            measured, declared,
            "the places that attach an extension to an agent changed for `{needle}`. Add or \
             grow a row in ATTACH_SITES saying how the new door keeps Model setup and Settings \
             out (by identity, `person_tools::capability_of_client`) and leaves a person's own \
             extension of the same name alone"
        );
    }
    for (needle, file, ..) in ATTACH_SITES {
        assert!(
            ATTACH_CALLS.contains(needle),
            "{file}'s row counts `{needle}`, which is not one of ATTACH_CALLS, so nothing measures it"
        );
    }
    // `Agent::add_extension(&agent, …)` would hide from the method-call count.
    let mut qualified = Vec::new();
    for (rel, lines) in &tree.production {
        for (ln, text) in lines {
            for owner in ["Agent::", "ExtensionManager::", "Self::"] {
                for call in ATTACH_CALLS {
                    let method = call.trim_matches(['.', '(']);
                    if text.split(owner).skip(1).any(|after| {
                        after
                            .strip_prefix(method)
                            .is_some_and(|rest| !rest.starts_with(is_word))
                    }) {
                        qualified.push(format!("{rel}:{ln}: {}", text.trim()));
                    }
                }
            }
        }
    }
    assert!(
        qualified.is_empty(),
        "attach an extension with a method call so the census above counts it: {qualified:#?}"
    );
}

/// Design §2.1: the readers that ask "what model is this chat bound to" (the
/// save checks, DR-16's raise comparators, the workflow seed) read the inner
/// language model (`bound_model_tier`, `bound_model_provider`), never the slot.
/// The slot's `tier()` is the folded, decision-lowered capability, and a raise
/// comparator that read it called a Versa-to-Versa move on a lowered chat a
/// raise from Public.
///
/// Each entry is a file (whole production text) or one function in it, and
/// names a token its body must still contain, so the scan cannot pass by
/// failing to find what it scans.
#[test]
fn save_checks_and_raise_comparators_read_the_bound_model_tier() {
    const SITES: &[(&str, Option<&str>, &str)] = &[
        (
            "crates/biorouter-server/src/routes/decisions.rs",
            None,
            "bound_model_provider()",
        ),
        (
            "crates/biorouter/src/workflow/runtime.rs",
            None,
            "bound_model_provider()",
        ),
        (
            "crates/biorouter/src/decision/save.rs",
            None,
            "bound_model_tier",
        ),
        // Gate A's HTTP body, extracted from `update_agent_provider` in PR 3 of
        // the models tab; DR-16's raise comparator moved with it.
        (
            "crates/biorouter-server/src/routes/agent.rs",
            Some("async fn bind_chat_provider("),
            "bound_model_tier()",
        ),
        // DR-21 asks the model the chat's row names, not the one a turn runs on. It is the
        // language model without its wrapper, which the entry after this one holds.
        (
            "crates/biorouter-server/src/routes/apps.rs",
            Some("async fn established_capability("),
            "own_model(&session)",
        ),
        (
            "crates/biorouter/src/agents/agent.rs",
            Some("pub async fn own_model("),
            "unwrap_decision_bound",
        ),
        (
            "crates/biorouter/src/agents/workspace_extension.rs",
            Some("async fn preflight_set_tools("),
            "target_bound_model_tier(",
        ),
    ];
    let tree = scan_tree();
    let mut offenders = Vec::new();
    for (rel, function, witness) in SITES {
        let lines = tree
            .production
            .get(*rel)
            .unwrap_or_else(|| panic!("{rel} is not in the production tree"));
        let text: String = lines
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let body = match function {
            None => text,
            Some(signature) => {
                let start = text
                    .find(signature)
                    .unwrap_or_else(|| panic!("{rel} no longer defines `{signature}`"));
                let open = start
                    + text
                        .get(start..)
                        .and_then(|rest| rest.find('{'))
                        .unwrap_or_else(|| panic!("`{signature}` has no body"));
                let mut depth = 0usize;
                let mut end = text.len();
                for (at, ch) in text.get(open..).unwrap_or_default().char_indices() {
                    match ch {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = open + at + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                text.get(start..end)
                    .unwrap_or_else(|| panic!("`{signature}` is not on character boundaries"))
                    .to_string()
            }
        };
        let squeezed: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            squeezed.contains(witness),
            "{rel} {function:?} no longer reads `{witness}`; the scan would pass vacuously"
        );
        // `.provider()` is the slot; `bound_model_provider()` does not match,
        // because its dot precedes `bound_model_`.
        let hits = squeezed.matches(".provider()").count();
        if hits > 0 {
            offenders.push(format!(
                "{rel} {function:?}: {hits} read(s) of `.provider()`"
            ));
        }
    }
    assert!(
        offenders.is_empty(),
        "a save check or raise comparator reads the folded slot instead of the bound language \
         model (`Agent::bound_model_tier` / `bound_model_provider`): {offenders:?}"
    );
}

// ---------------------------------------------------------------------------
// DR-33: the provider a turn's requests run on never decides a tier.
// ---------------------------------------------------------------------------

/// What a function on a turn's path does with the provider the turn's
/// requests run on, when it hands that provider to something else.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HandOff {
    /// Another holder in [`TURN_PROVIDER_HOLDERS`]; the census follows it.
    Follow,
    /// The provider keeps going under a name this holder already follows,
    /// or is the request itself. Nothing reads a tier there.
    Carry,
    /// Something that reads the provider's tier, affiliation or decision
    /// model's cause, allowed only for the reason written beside it.
    Reader,
}

/// One function that holds the turn's request provider.
struct TurnProviderHolder {
    file: &'static str,
    /// The text that opens the function, unique in the file's production code.
    signature: &'static str,
    /// The names the provider has inside it.
    names: &'static [&'static str],
    /// Every callee the provider is handed to, measured and declared equal.
    hand_offs: &'static [(&'static str, HandOff, &'static str)],
}

/// Where the provider the reply loop sends requests on goes, from
/// `reply_internal` down.
///
/// At a non-Normal reasoning effort `Agent::provider_with_effort` rebuilds that
/// provider around the language model ALONE, without the decision-bound
/// wrapper `install_bound_provider` puts in the slot, so its `tier()`,
/// `affiliation()` and `decision_lowered_by()` are the model's and not the
/// chat's. A gate that judged with it would let a private model with a public
/// decision model (DR-33's Versa plus Baseten) reach private data at Quick or
/// Deep effort and not at Normal. Every gate reads the slot instead; this keeps
/// it that way. A new hand-off has to be classified here before it lands.
const TURN_PROVIDER_HOLDERS: &[TurnProviderHolder] = &[
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn reply_internal(",
        // `reply_provider` is the effort-rebuilt provider when there is one, else the
        // slot's own, read once as `bound`. `bound` is not one of these names: it is
        // what the chat is bound to, so a turn held to public models is judged by it.
        // While tiers are on, `provider_with_effort` hands back a model built again only
        // when its tier is `bound`'s own, so that judgement holds for the one the turn
        // runs on.
        names: &["turn_provider", "reply_provider", "iteration_provider"],
        hand_offs: &[
            (
                "let iteration_provider",
                HandOff::Carry,
                "one request's pin of `reply_provider`",
            ),
            ("prepare_reply_context", HandOff::Follow, ""),
            ("prepare_tools_and_prompt_for_provider", HandOff::Follow, ""),
            ("check_crew_before_request", HandOff::Follow, ""),
            ("issue_tool_bridge", HandOff::Follow, ""),
            ("persist_composite_provider_state", HandOff::Follow, ""),
            ("stream_response_from_provider", HandOff::Follow, ""),
            ("note_spawning_request", HandOff::Follow, ""),
            (
                "SpecialTokenPolicy::for_provider",
                HandOff::Reader,
                "selects output neutralization for the request model's chat template",
            ),
            (
                "context_usage",
                HandOff::Reader,
                "measures the context meter using the request model's window and token calibration",
            ),
            (
                "field provider",
                HandOff::Carry,
                "ContextActionContext carries the request model. The context-action field \
                 census below follows it through the check before compaction",
            ),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn prepare_reply_context(",
        names: &["provider"],
        hand_offs: &[("prepare_tools_and_prompt_for_provider", HandOff::Follow, "")],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/reply_parts.rs",
        signature: "pub(super) async fn prepare_tools_and_prompt_for_provider(",
        names: &["provider"],
        hand_offs: &[
            ("prepare_model_tool_surface", HandOff::Follow, ""),
            (
                "runs_on_this_machine",
                HandOff::Reader,
                "asks where inference runs, to pick the system prompt's variant and clock: a \
                 property of the model the request runs on, which no privacy decision reads",
            ),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/reply_parts.rs",
        signature: "async fn prepare_model_tool_surface(",
        names: &["provider"],
        hand_offs: &[
            ("prepare_coding_agent_bridge_plan", HandOff::Follow, ""),
            (
                "runs_on_this_machine",
                HandOff::Reader,
                "selects the prompt variant for offering the context tool. \
                 context_tool_allowed independently checks the spawn clamp and Crew scope",
            ),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "pub(super) async fn prepare_coding_agent_bridge_plan(",
        names: &["iteration_provider", "judged"],
        hand_offs: &[
            (
                "match arm",
                HandOff::Carry,
                "`judged` is the slot's provider whenever that one is Public, and the request's \
                 only while the slot is Private, where no decision model lowered the chat",
            ),
            (
                "Mutex::new",
                HandOff::Reader,
                "the bridge's capability, sampled once off `judged`: the lesser of the chat's \
                 (the slot's) and the request's provider's, so never wider than either",
            ),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn check_crew_before_request(",
        names: &["request_provider"],
        hand_offs: &[(
            "check_provider_dispatch",
            HandOff::Reader,
            "Crew's binding and fresh workspace admission are about the model the request runs \
             on. The tier half of it reads the model's own tier at a non-Normal effort, so the \
             same function then asks Crew about the slot's provider (`check_provider_use` on \
             `bound_provider_unchecked()`), which a Normal-effort request is already checked on",
        )],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn issue_tool_bridge(",
        names: &["iteration_provider"],
        hand_offs: &[
            ("coding_agent_bridge_subagent_context", HandOff::Follow, ""),
            ("chat_bridge_dispatch", HandOff::Follow, ""),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn coding_agent_bridge_subagent_context(",
        names: &["iteration_provider"],
        hand_offs: &[(
            "TaskConfig::new",
            HandOff::Reader,
            "a bridged child's spawn reads the parent's effective tier off it. Only a provider \
             that needs a bridge gets here, and every one is Public, so a fold cannot change \
             its tier, affiliation or cause \
             (`every_bridge_provider_is_public_so_a_fold_cannot_change_it`)",
        )],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "fn chat_bridge_dispatch(",
        names: &["iteration_provider"],
        hand_offs: &[(
            "field ingest_provider",
            HandOff::Reader,
            "a bridged knowledge ingest runs on it and ratchets the base by its tier. Only a \
             bridge provider gets here, and every one is Public \
             (`every_bridge_provider_is_public_so_a_fold_cannot_change_it`)",
        )],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn persist_composite_provider_state(",
        names: &["provider"],
        hand_offs: &[],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/reply_parts.rs",
        signature: "pub(crate) async fn stream_response_from_provider(",
        names: &["provider"],
        hand_offs: &[
            (
                "let provider",
                HandOff::Carry,
                "re-binds the same provider under the same name to move it into the stream",
            ),
            ("begin_cache_request", HandOff::Follow, ""),
            ("open_provider_stream", HandOff::Follow, ""),
        ],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/reply_parts.rs",
        signature: "async fn open_provider_stream(",
        names: &["provider"],
        hand_offs: &[],
    },
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/cache_keepalive.rs",
        signature: "pub(super) async fn begin_cache_request(",
        names: &["serving"],
        hand_offs: &[(
            "statement",
            HandOff::Carry,
            "copies the request provider into the replay; refresh admission reads the current              slot and freshly loaded chat classification, and requires pointer identity",
        )],
    },
    // Asks the provider only its `get_name()`, the label the spawn's usage-limit
    // gate prices the not-yet-recorded request by (`UnrecordedRequest::provider`,
    // read by `price_request`), and only when the usage names no provider.
    // Followed rather than excused, so a tier read added here fails the census.
    TurnProviderHolder {
        file: "crates/biorouter/src/agents/agent.rs",
        signature: "async fn note_spawning_request(",
        names: &["provider"],
        hand_offs: &[],
    },
];

/// Methods that read what DR-33 folds, and which nothing may ask of the
/// turn's request provider.
const FOLDED_READS: &[&str] = &["tier", "affiliation", "decision_lowered_by"];

/// Calls and methods that hand the value straight through; the walk looks at
/// whatever receives their result instead.
const PASS_THROUGH_CALLS: &[&str] = &["Arc::clone", "clone", "Some", ""];
const PASS_THROUGH_METHODS: &[&str] = &["as_ref", "clone"];

/// How one occurrence of a holder's name is used.
#[derive(Debug, PartialEq, Eq)]
enum ProviderUse {
    /// A parameter, a `let` or a field pattern: where the name is bound.
    Bound,
    /// `name.method(..)` for a method that reads no folded value.
    Method,
    /// `name.tier()` and the other two, possibly after `.as_ref()`.
    FoldedRead(String),
    /// The value is handed to this callee.
    HandedTo(String),
}

fn skip_space(c: &[char], mut i: usize) -> usize {
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    i
}

fn closing_paren(c: &[char], open: usize) -> usize {
    let mut depth = 0usize;
    for (i, ch) in c.iter().enumerate().skip(open) {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    c.len()
}

/// `Type::name` when the path names a type's function, else the last segment.
fn callee_name(path: &str) -> String {
    let segments: Vec<&str> = path.split("::").filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [.., owner, last] if owner.starts_with(char::is_uppercase) && *owner != "Self" => {
            format!("{owner}::{last}")
        }
        [.., last] => (*last).to_string(),
    }
}

/// Who receives the value whose expression starts at `start`.
fn receiver_of(c: &[char], start: usize) -> String {
    let mut pos = start;
    loop {
        let mut depth = 0usize;
        let mut i = pos;
        let mut open = None;
        while i > 0 {
            i -= 1;
            let ch = c[i];
            if depth == 0 {
                match ch {
                    '(' => {
                        open = Some(i);
                        break;
                    }
                    '{' | '[' | '}' | ';' => break,
                    ')' | ']' => depth += 1,
                    _ => {}
                }
            } else {
                match ch {
                    ')' | ']' | '}' => depth += 1,
                    '(' | '[' | '{' => depth -= 1,
                    _ => {}
                }
            }
        }
        let Some(open) = open else {
            let before: String = c[..pos].iter().collect();
            let before = before.trim_end().trim_end_matches('&').trim_end();
            let last_word = |text: &str| {
                text.trim_end()
                    .rsplit(|ch: char| !is_word(ch))
                    .next()
                    .unwrap_or_default()
                    .to_string()
            };
            return if before.ends_with("=>") {
                "match arm".to_string()
            } else if before.ends_with('=') {
                format!("let {}", last_word(before.trim_end_matches('=')))
            } else if before.ends_with(':') && !before.ends_with("::") {
                format!("field {}", last_word(before.trim_end_matches(':')))
            } else if last_word(before) == "match" {
                "match".to_string()
            } else {
                "statement".to_string()
            };
        };
        let mut j = open;
        while j > 0 && c[j - 1].is_whitespace() {
            j -= 1;
        }
        let end = j;
        while j > 0 && (is_word(c[j - 1]) || c[j - 1] == ':' || c[j - 1] == '!') {
            j -= 1;
        }
        let path: String = c[j..end].iter().collect();
        let callee = callee_name(&path);
        if PASS_THROUGH_CALLS.contains(&callee.as_str()) {
            pos = j;
            continue;
        }
        return callee;
    }
}

/// Classify the occurrence of a name spanning `start..end`.
fn provider_use(c: &[char], start: usize, end: usize) -> ProviderUse {
    let mut i = skip_space(c, end);
    if c.get(i) == Some(&':') && c.get(i + 1) != Some(&':') {
        return ProviderUse::Bound;
    }
    if c.get(i) == Some(&'=') && !matches!(c.get(i + 1), Some('=') | Some('>')) {
        return ProviderUse::Bound;
    }
    while c.get(i) == Some(&'.') {
        let at = skip_space(c, i + 1);
        let mut k = at;
        while k < c.len() && is_word(c[k]) {
            k += 1;
        }
        let method: String = c[at..k].iter().collect();
        let paren = skip_space(c, k);
        if c.get(paren) != Some(&'(') {
            // `.await`, or a field of the provider: no folded value either way.
            return ProviderUse::Method;
        }
        if FOLDED_READS.contains(&method.as_str()) {
            return ProviderUse::FoldedRead(method);
        }
        if !PASS_THROUGH_METHODS.contains(&method.as_str()) {
            return ProviderUse::Method;
        }
        i = skip_space(c, closing_paren(c, paren) + 1);
    }
    ProviderUse::HandedTo(receiver_of(c, start))
}

/// Every use of `names` in `body`, skipping a name that is a field or a path
/// segment of something else (`self.provider`, `usage.provider`).
fn provider_uses(body: &str, names: &[&str]) -> Vec<(String, ProviderUse)> {
    let c: Vec<char> = body.chars().collect();
    let mut out = Vec::new();
    for name in names {
        let pat: Vec<char> = name.chars().collect();
        let mut i = 0usize;
        while i + pat.len() <= c.len() {
            let whole = c[i..i + pat.len()] == pat[..]
                && (i == 0 || !is_word(c[i - 1]))
                && (i + pat.len() == c.len() || !is_word(c[i + pat.len()]));
            if !whole {
                i += 1;
                continue;
            }
            let of_something_else = i > 0 && (c[i - 1] == '.' || c[i - 1] == ':');
            if !of_something_else {
                out.push((name.to_string(), provider_use(&c, i, i + pat.len())));
            }
            i += pat.len();
        }
    }
    out
}

/// The production text of the function `signature` opens, from the signature
/// to its closing brace.
fn function_text(tree: &Tree, rel: &str, signature: &str) -> String {
    let text: String = tree
        .production
        .get(rel)
        .unwrap_or_else(|| panic!("{rel} is not in the production tree"))
        .iter()
        .map(|(_, t)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        text.matches(signature).count(),
        1,
        "`{signature}` must open exactly one function in {rel}"
    );
    let start = text.find(signature).unwrap();
    let open = start
        + text
            .get(start..)
            .and_then(|rest| rest.find('{'))
            .expect("a function body");
    let mut depth = 0usize;
    for (at, ch) in text.get(open..).unwrap_or_default().char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return text
                        .get(start..=open + at)
                        .expect("a function on character boundaries")
                        .to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{signature}` in {rel} never closes");
}

/// The instrument, on code it must catch. A census that cannot fail passes on
/// any tree.
#[test]
fn the_turn_provider_census_catches_what_it_is_for() {
    let uses = |src: &str| provider_uses(src, &["iteration_provider"]);
    assert_eq!(
        uses("let t = iteration_provider.tier();"),
        vec![(
            "iteration_provider".into(),
            ProviderUse::FoldedRead("tier".into())
        )]
    );
    assert_eq!(
        uses("x(iteration_provider\n    .as_ref()\n    .affiliation())"),
        vec![(
            "iteration_provider".into(),
            ProviderUse::FoldedRead("affiliation".into())
        )]
    );
    assert_eq!(
        uses("let s: SharedProvider = Arc::new(Mutex::new(Some(Arc::clone(iteration_provider))));"),
        vec![(
            "iteration_provider".into(),
            ProviderUse::HandedTo("Mutex::new".into())
        )],
        "the throwaway slot the bridge plan used to sample"
    );
    assert_eq!(
        uses("crew.check_provider_dispatch(id, iteration_provider.as_ref()).await?;"),
        vec![(
            "iteration_provider".into(),
            ProviderUse::HandedTo("check_provider_dispatch".into())
        )]
    );
    assert_eq!(
        uses("f(iteration_provider: &Arc<dyn Provider>) { iteration_provider.get_name(); }"),
        vec![
            ("iteration_provider".into(), ProviderUse::Bound),
            ("iteration_provider".into(), ProviderUse::Method)
        ]
    );
    assert_eq!(
        uses("let p = self.iteration_provider.tier();"),
        vec![],
        "a field of something else is not the name"
    );
}

/// DR-33: nothing on a turn's path reads `tier()`, `affiliation()` or
/// `decision_lowered_by()`, or samples a `CallCapability`, off the provider the
/// turn's requests run on, except the readers [`TURN_PROVIDER_HOLDERS`] names
/// with a reason. See that table for why.
#[test]
fn the_turn_provider_never_decides_a_tier() {
    let tree = scan_tree();

    // The name-based scanner intentionally ignores struct fields. Pin every use
    // of the request provider carried by ContextActionContext, in dispatch order.
    let actions: String = tree.production["crates/biorouter/src/agents/context_actions.rs"]
        .iter()
        .flat_map(|(_, line)| line.chars())
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let mut rest = actions.as_str();
    for witness in [
        "context.provider.get_model_config().context_limit()",
        "context_usage(context.provider.as_ref(),",
        "self.check_crew_before_request(id,context.provider,context.rebuilt_for_effort).await",
        "compact_messages_with_notes(context.provider.as_ref(),",
        "context.provider.get_name()",
    ] {
        let (before, after) = rest
            .split_once(witness)
            .unwrap_or_else(|| panic!("missing or reordered provider use: {witness}"));
        assert!(
            !before.contains(".provider"),
            "unclassified context provider use before {witness}"
        );
        rest = after;
    }
    assert!(
        !rest.contains(".provider"),
        "unclassified context provider use"
    );
    let holders: Vec<String> = TURN_PROVIDER_HOLDERS
        .iter()
        .map(|holder| {
            let name = holder.signature.split("fn ").nth(1).unwrap_or_default();
            name.trim_end_matches('(').to_string()
        })
        .collect();
    let mut failures = Vec::new();
    for holder in TURN_PROVIDER_HOLDERS {
        let body = function_text(&tree, holder.file, holder.signature);
        let uses = provider_uses(&body, holder.names);
        assert!(
            uses.iter().any(|(_, kind)| *kind != ProviderUse::Bound),
            "`{}` in {} no longer uses {:?}; the census would pass on nothing",
            holder.signature,
            holder.file,
            holder.names
        );
        let mut measured = std::collections::BTreeSet::new();
        for (name, kind) in &uses {
            match kind {
                ProviderUse::FoldedRead(method) => failures.push(format!(
                    "`{}` ({}) reads `{name}.{method}()`: at a non-Normal effort that is the \
                     model's value, not the chat's. Read the slot (`self.provider`)",
                    holder.signature, holder.file
                )),
                ProviderUse::HandedTo(callee) => {
                    measured.insert(callee.clone());
                }
                ProviderUse::Bound | ProviderUse::Method => {}
            }
        }
        // A capability sampled straight off one of the names, with no slot
        // in between, is the same read.
        let squeezed: String = body.chars().filter(|ch| !ch.is_whitespace()).collect();
        for name in holder.names {
            for spelling in [format!("sample(&{name})"), format!("sample({name})")] {
                if squeezed.contains(&spelling) {
                    failures.push(format!(
                        "`{}` ({}) samples a capability off `{name}`",
                        holder.signature, holder.file
                    ));
                }
            }
        }
        let declared: std::collections::BTreeSet<String> = holder
            .hand_offs
            .iter()
            .map(|(callee, ..)| callee.to_string())
            .collect();
        if measured != declared {
            failures.push(format!(
                "`{}` ({}) hands the turn's provider to {measured:?}, but the census declares \
                 {declared:?}. Classify each new receiver in TURN_PROVIDER_HOLDERS: follow it \
                 as a holder, or say why what it reads is not a tier decision",
                holder.signature, holder.file
            ));
        }
        for (callee, kind, reason) in holder.hand_offs {
            let is_holder = holders.iter().any(|h| h.as_str() == *callee);
            match kind {
                HandOff::Follow if !is_holder => failures.push(format!(
                    "`{callee}` is followed but is not in TURN_PROVIDER_HOLDERS"
                )),
                HandOff::Carry | HandOff::Reader if is_holder => failures.push(format!(
                    "`{callee}` is a holder, so it must be followed, not excused"
                )),
                HandOff::Carry | HandOff::Reader if reason.trim().is_empty() => failures.push(
                    format!("`{callee}` in `{}` has no reason", holder.signature),
                ),
                _ => {}
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// ---------------------------------------------------------------------------
// The scanner.
// ---------------------------------------------------------------------------

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Blank out comment bodies, string bodies and char literals, **preserving line
/// numbering and every brace that is really a brace**.
///
/// Without this the census counts a guard named in a doc comment as a caller —
/// which is the grep gate this campaign already shipped once — and a `}` inside
/// a string literal ends a `#[cfg(test)] mod tests` early, dragging test code
/// back into the production view. Both failures are silent and both make the
/// gate greener than the tree.
fn strip_lexical(src: &str) -> Vec<String> {
    #[derive(PartialEq)]
    enum S {
        Code,
        Line,
        Block(usize),
        Str,
        Raw(usize),
        Char,
    }
    let b: Vec<char> = src.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut st = S::Code;
    let mut escape = false;
    let mut i = 0usize;
    while i < b.len() {
        let ch = b[i];
        if escape && ch != '\n' {
            escape = false;
            line.push(' ');
            i += 1;
            continue;
        }
        escape = false;
        if ch == '\n' {
            out.push(std::mem::take(&mut line));
            if st == S::Line {
                st = S::Code;
            }
            i += 1;
            continue;
        }
        let two: String = b[i..(i + 2).min(b.len())].iter().collect();
        match st {
            S::Line => {
                line.push(' ');
                i += 1;
            }
            S::Block(depth) => {
                if two == "*/" {
                    st = if depth == 1 {
                        S::Code
                    } else {
                        S::Block(depth - 1)
                    };
                    line.push_str("  ");
                    i += 2;
                } else if two == "/*" {
                    st = S::Block(depth + 1);
                    line.push_str("  ");
                    i += 2;
                } else {
                    line.push(' ');
                    i += 1;
                }
            }
            S::Str => {
                if ch == '\\' {
                    escape = true;
                    line.push(' ');
                    i += 1;
                } else if ch == '"' {
                    st = S::Code;
                    line.push('"');
                    i += 1;
                } else {
                    line.push(' ');
                    i += 1;
                }
            }
            S::Raw(hashes) => {
                let closes = ch == '"'
                    && b[i + 1..(i + 1 + hashes).min(b.len())]
                        .iter()
                        .filter(|c| **c == '#')
                        .count()
                        == hashes;
                if closes {
                    st = S::Code;
                    for _ in 0..=hashes {
                        line.push(' ');
                    }
                    i += 1 + hashes;
                } else {
                    line.push(' ');
                    i += 1;
                }
            }
            S::Char => {
                if ch == '\\' {
                    escape = true;
                    line.push(' ');
                    i += 1;
                } else if ch == '\'' {
                    st = S::Code;
                    line.push('\'');
                    i += 1;
                } else {
                    line.push(' ');
                    i += 1;
                }
            }
            S::Code => {
                if two == "//" {
                    st = S::Line;
                    line.push_str("  ");
                    i += 2;
                } else if two == "/*" {
                    st = S::Block(1);
                    line.push_str("  ");
                    i += 2;
                } else if ch == 'r' && i + 1 < b.len() && (b[i + 1] == '"' || b[i + 1] == '#') {
                    // `r"…"` or `r#"…"#`; anything else starting with `r` is an
                    // identifier and must fall through untouched.
                    let mut j = i + 1;
                    let mut hashes = 0usize;
                    while j < b.len() && b[j] == '#' {
                        hashes += 1;
                        j += 1;
                    }
                    if j < b.len() && b[j] == '"' {
                        st = S::Raw(hashes);
                        for _ in i..=j {
                            line.push(' ');
                        }
                        i = j + 1;
                    } else {
                        line.push(ch);
                        i += 1;
                    }
                } else if ch == '"' {
                    st = S::Str;
                    line.push('"');
                    i += 1;
                } else if ch == '\'' {
                    // A char literal is `'x'` or `'\x'`; anything else is a
                    // lifetime and must stay in the code text.
                    let is_char = (i + 2 < b.len() && b[i + 1] != '\\' && b[i + 2] == '\'')
                        || (i + 3 < b.len() && b[i + 1] == '\\' && b[i + 3] == '\'');
                    if is_char {
                        st = S::Char;
                        line.push(' ');
                        i += 1;
                    } else {
                        line.push(ch);
                        i += 1;
                    }
                } else {
                    line.push(ch);
                    i += 1;
                }
            }
        }
    }
    out.push(line);
    out
}

/// Lines belonging to a `#[cfg(test)]` item, by brace matching over code text.
fn test_region(code: &[String]) -> Vec<bool> {
    let mut skip = vec![false; code.len()];
    let mut i = 0usize;
    while i < code.len() {
        let t = code[i].trim_start();
        if t.starts_with("#[cfg(test)]") || t.starts_with("#[cfg(all(test") {
            let mut j = i;
            let mut depth: i64 = 0;
            let mut opened = false;
            while j < code.len() {
                for ch in code[j].chars() {
                    if ch == '{' {
                        depth += 1;
                        opened = true;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                }
                if opened && depth <= 0 {
                    break;
                }
                // `#[cfg(test)] use …;` — an item with no block.
                if !opened && code[j].trim_end().ends_with(';') {
                    break;
                }
                j += 1;
            }
            for entry in skip.iter_mut().take((j + 1).min(code.len())).skip(i) {
                *entry = true;
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    skip
}

/// Is this a production source file? `crates/*/tests/**` are integration tests;
/// `tests.rs`, `*_test.rs`, `*_tests.rs` and `src/**/tests/**` are test modules
/// that happen to live under `src/`.
fn is_production_file(rel: &str) -> bool {
    let Some((_, tail)) = rel.split_once("/src/") else {
        return false;
    };
    if tail.starts_with("tests/") || tail.contains("/tests/") {
        return false;
    }
    let base = tail.rsplit('/').next().unwrap_or(tail);
    !(base == "tests.rs"
        || base.ends_with("_tests.rs")
        || base.ends_with("_test.rs")
        || base.starts_with("tests_"))
}

struct Tree {
    /// repo-relative path → production code lines (1-based line number, text)
    production: BTreeMap<String, Vec<(usize, String)>>,
    /// Everything the production view excludes: test regions, test files. Used
    /// only by the controls.
    excluded_text: String,
}

fn scan_tree() -> Arc<Tree> {
    // All checks inspect the same immutable checkout. OnceLock retries a failed
    // scan so each check still reports the offending file if a read panics.
    static TREE: OnceLock<Arc<Tree>> = OnceLock::new();
    Arc::clone(TREE.get_or_init(|| Arc::new(read_source_tree())))
}

fn read_source_tree() -> Tree {
    let root = repo_root();
    let mut production = BTreeMap::new();
    let mut excluded_text = String::new();
    for entry in walkdir::WalkDir::new(root.join("crates")) {
        let entry = entry.expect("the census must not silently skip an unreadable directory");
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = p
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let src = std::fs::read_to_string(p)
            .unwrap_or_else(|e| panic!("the census could not read {rel}: {e}"));
        if !is_production_file(&rel) {
            excluded_text.push_str(&src);
            continue;
        }
        let code = strip_lexical(&src);
        assert_eq!(
            code.len(),
            // `split`, not `lines`: a trailing newline ends a line here, and the
            // census reports 1-based line numbers that must match the file.
            src.split('\n').count(),
            "the lexer lost or invented lines in {rel}; every line number the census reports \
             would be wrong"
        );
        let skip = test_region(&code);
        let mut lines = Vec::new();
        for (idx, text) in code.iter().enumerate() {
            if skip[idx] {
                excluded_text.push_str(text);
                excluded_text.push('\n');
            } else {
                lines.push((idx + 1, text.clone()));
            }
        }
        production.insert(rel, lines);
    }
    Tree {
        production,
        excluded_text,
    }
}

/// Which of a file's production lines lie inside a `macro_rules!` definition, by brace
/// matching over code text (comments and string bodies are already blanked). The
/// definition's own line counts; a `macro_rules!` written with `(…);` or `[…];` is matched
/// on the same bracket kind.
fn macro_rules_bodies(lines: &[(usize, String)]) -> Vec<bool> {
    let mut inside = vec![false; lines.len()];
    let mut i = 0usize;
    while i < lines.len() {
        let Some((_, rest)) = lines[i].1.split_once("macro_rules!") else {
            i += 1;
            continue;
        };
        let open = rest.chars().find(|ch| matches!(ch, '{' | '(' | '['));
        let close = match open {
            Some('{') => '}',
            Some('(') => ')',
            Some('[') => ']',
            _ => '}',
        };
        let open = open.unwrap_or('{');
        let mut depth: i64 = 0;
        let mut opened = false;
        let mut j = i;
        while j < lines.len() {
            let text = if j == i { rest } else { lines[j].1.as_str() };
            for ch in text.chars() {
                if ch == open {
                    depth += 1;
                    opened = true;
                } else if ch == close {
                    depth -= 1;
                }
            }
            inside[j] = true;
            if opened && depth <= 0 {
                break;
            }
            j += 1;
        }
        i = j + 1;
    }
    inside
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Occurrences of `ident` as a whole identifier in one line of code text, split
/// into calls (`ident(`, allowing spaces) and bare references.
fn occurrences(line: &str, ident: &str) -> (usize, usize) {
    // Nearly no line holds the name, and copying each one took the census 2 minutes.
    if !line.contains(ident) {
        return (0, 0);
    }
    let chars: Vec<char> = line.chars().collect();
    let pat: Vec<char> = ident.chars().collect();
    let (mut calls, mut refs) = (0usize, 0usize);
    let mut i = 0usize;
    while i + pat.len() <= chars.len() {
        if chars[i..i + pat.len()] == pat[..]
            && (i == 0 || !is_word(chars[i - 1]))
            && (i + pat.len() == chars.len() || !is_word(chars[i + pat.len()]))
        {
            let mut j = i + pat.len();
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            if chars.get(j) == Some(&'(') {
                calls += 1;
            } else {
                refs += 1;
            }
            i += pat.len();
        } else {
            i += 1;
        }
    }
    (calls, refs)
}

/// Does this line define `fn <ident>`? The definition is not a call site.
fn defines(line: &str, ident: &str) -> bool {
    let t = line.trim_start();
    let t = t.strip_prefix("pub ").unwrap_or(t);
    let t = match t.split_once(") ") {
        // `pub(crate) fn`, `pub(in …) fn`
        Some((_, rest)) if t.starts_with("pub(") => rest,
        _ => t,
    };
    let t = t.strip_prefix("async ").unwrap_or(t);
    let t = t.strip_prefix("const ").unwrap_or(t);
    let t = t.strip_prefix("unsafe ").unwrap_or(t);
    let t = t.strip_prefix("async ").unwrap_or(t);
    t.strip_prefix("fn ")
        .map(|rest| rest.trim_start().starts_with(ident))
        .unwrap_or(false)
        && t.strip_prefix("fn ").is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.len() == ident.len() || !is_word(rest.chars().nth(ident.len()).unwrap_or(' '))
        })
}

/// Measure one guard across the production tree: file → counts.
fn measure(tree: &Tree, ident: &str, defined_in: &str) -> BTreeMap<String, Counts> {
    let mut out: BTreeMap<String, Counts> = BTreeMap::new();
    for (rel, lines) in &tree.production {
        // Most files never name the guard, so nothing below could count a line of them.
        if !lines.iter().any(|(_, text)| text.contains(ident)) {
            continue;
        }
        // A `use` statement may span lines; track it so every line of one counts
        // as an import.
        let mut in_use = false;
        for (_, text) in lines {
            let t = text.trim_start();
            let t_nopub = t.strip_prefix("pub ").unwrap_or(t);
            if !in_use && (t_nopub.starts_with("use ") || t_nopub.starts_with("use\t")) {
                in_use = true;
            }
            let this_is_use = in_use;
            if in_use && text.contains(';') {
                in_use = false;
            }
            let (mut calls, refs) = occurrences(text, ident);
            if rel == defined_in && defines(text, ident) {
                // The definition line itself: `fn may_read(` reads as a call.
                calls = calls.saturating_sub(1);
            }
            if calls + refs == 0 {
                continue;
            }
            let e = out.entry(rel.clone()).or_insert(c(0, 0, 0));
            if this_is_use {
                e.imports += calls + refs;
            } else {
                e.calls += calls;
                e.refs += refs;
            }
        }
    }
    out.retain(|_, v| *v != c(0, 0, 0));
    out
}

/// Production `pub fn` names defined in `file`.
fn public_fns(tree: &Tree, file: &str) -> Vec<String> {
    let lines = tree
        .production
        .get(file)
        .unwrap_or_else(|| panic!("{file} is not in the production scan; did it move?"));
    let mut out = Vec::new();
    for (_, text) in lines {
        let t = text.trim_start();
        if !t.starts_with("pub ") && !t.starts_with("pub(") {
            continue;
        }
        let after = match t.split_once(" fn ") {
            Some((_, rest)) => rest,
            None => continue,
        };
        let name: String = after
            .trim_start()
            .chars()
            .take_while(|ch| is_word(*ch))
            .collect();
        if !name.is_empty() {
            out.push(name);
        }
    }
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------
// The controls. A completeness test never seen to fail is not known to work,
// and a walk that reads nothing reports the same clean tree as a clean tree.
// ---------------------------------------------------------------------------

#[test]
fn census_checks_share_the_source_scan_across_threads() {
    let first = scan_tree();
    let other = std::thread::spawn(scan_tree)
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert!(std::ptr::eq(&first.production, &other.production));
    assert!(std::ptr::eq(&first.excluded_text, &other.excluded_text));
}

#[test]
fn occurrences_counts_whole_names_only() {
    for (line, expected) in [
        ("", (0, 0)),
        ("may_write(x)", (0, 0)),
        ("may_reader(x) + dismay_read(x)", (0, 0)),
        ("if may_read(x) && may_read  (y) {", (2, 0)),
        (".filter(may_read)", (0, 1)),
        ("may_read", (0, 1)),
        (
            "é.may_read(é) || may_readé(x) || visibility::may_read",
            (1, 1),
        ),
    ] {
        assert_eq!(occurrences(line, "may_read"), expected, "{line}");
    }
}

#[test]
fn the_scan_really_separates_production_from_tests() {
    let tree = scan_tree();
    assert!(
        tree.production.len() >= 400,
        "only {} production .rs files were scanned (520 when this census was written). A \
         broken walk reports the same empty set as a clean tree.",
        tree.production.len()
    );
    // One direction: spellings only tests use must be absent from the production
    // view. `CallCapability::for_test*` is the marker — production capabilities
    // come from `sample` or `public_enforced` — and `#[test]` is the blunt one.
    //
    // The two test attributes are not a leak inside a `macro_rules!` body: that is a
    // template the library never compiles, and a test it writes exists only where the
    // macro is invoked (`keep_this_test_binary_off_the_os_credential_store!` writes one
    // into every test binary, and its own census holds every invocation to test code).
    // Those lines stay in the production view; only this marker check passes over them.
    for marker in [
        "for_test_restricted",
        "CallCapability::for_test",
        "#[test]",
        "#[tokio::test]",
    ] {
        let attribute = marker.starts_with("#[");
        let hits: Vec<String> = tree
            .production
            .iter()
            .flat_map(|(rel, lines)| {
                let template = macro_rules_bodies(lines);
                lines
                    .iter()
                    .enumerate()
                    .filter(move |(i, (_, t))| t.contains(marker) && !(attribute && template[*i]))
                    .map(move |(_, (ln, _))| format!("{rel}:{ln}"))
            })
            .collect();
        assert!(
            hits.is_empty(),
            "`{marker}` is test-only, and the census counted it as production at {hits:?}. \
             The `#[cfg(test)]` split is leaking, so every 'has a live caller' verdict below \
             may be a test caller wearing a production hat."
        );
    }
    // The other direction: the test text must be non-empty and must contain what
    // was removed. Otherwise "no production caller" could mean "no file read".
    assert!(
        tree.excluded_text.contains("for_test_restricted"),
        "the excluded text does not contain a spelling that certainly exists in the tree's \
         tests, so the split removed the wrong half"
    );
}

#[test]
fn the_registry_covers_every_guard_module() {
    let tree = scan_tree();
    let mut missing: Vec<String> = Vec::new();
    for module in COMPLETE_MODULES {
        for name in public_fns(&tree, module) {
            if !REGISTRY
                .iter()
                .any(|g| g.ident == name && g.defined_in == *module)
            {
                missing.push(format!("{module}::{name}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "a public function was added to a guard module and no census row classifies it: \
         {missing:?}\n\n\
         Every public function in these modules is a reach decision, so a new one is either \
         wired (add a `Status::Wired` row naming its callers) or it is the next `may_read`, \
         a correct, tested predicate that nothing calls. Deciding which is the point of the \
         build being red."
    );
}

#[test]
fn every_privacy_guard_has_a_live_caller_or_a_reason() {
    let tree = scan_tree();

    // ---- 1. The measured map must equal the declared one, exactly.
    let mut drift: Vec<String> = Vec::new();
    for guard in REGISTRY {
        let measured = measure(&tree, guard.ident, guard.defined_in);
        let declared: BTreeMap<String, Counts> = guard
            .sites
            .iter()
            .map(|s| (s.file.to_string(), s.counts))
            .collect();
        assert_eq!(
            guard.sites.len(),
            declared.len(),
            "`{}` declares the same file twice; merge the rows",
            guard.ident
        );
        if measured != declared {
            let described: String = guard
                .sites
                .iter()
                .map(|s| {
                    format!(
                        "      {} {:?} {:?}\n        {}\n",
                        s.file, s.counts, s.kind, s.what
                    )
                })
                .collect();
            drift.push(format!(
                "  {} ({})\n    declared:\n{described}    measured: {measured:?}\n",
                guard.ident, guard.defined_in
            ));
        }
    }
    assert!(
        drift.is_empty(),
        "the places a privacy guard is named have changed:\n\n{}\n\
         If a call was ADDED, add or grow the site row saying what it is. If a call was \
         REMOVED, that is the defect this census exists to catch: a guard loses its last \
         caller and every behavioural test still passes, because the unit under test is still \
         correct.",
        drift.join("\n")
    );

    // ---- 2. The wiring verdicts, over REAL sites only.
    let mut failures: Vec<String> = Vec::new();
    for guard in REGISTRY {
        let real_outside: usize = guard
            .sites
            .iter()
            .filter(|s| s.kind == SiteKind::Guard && s.file != guard.defined_in)
            .map(|s| s.counts.calls + s.counts.refs)
            .sum();
        let real_inside: usize = guard
            .sites
            .iter()
            .filter(|s| s.kind == SiteKind::Guard && s.file == guard.defined_in)
            .map(|s| s.counts.calls + s.counts.refs)
            .sum();
        match guard.status {
            Status::Wired => {
                if real_outside == 0 {
                    failures.push(format!(
                        "  {} ({}) is declared WIRED and has no live caller outside its own \
                         file.\n    It decides: {}\n    This is the release blocker recurring: \
                         the predicate is still correct, its unit tests still pass, and nothing \
                         asks it.",
                        guard.ident, guard.defined_in, guard.decides
                    ));
                }
            }
            Status::WiredThrough(parent) => {
                if real_inside == 0 {
                    failures.push(format!(
                        "  {} ({}) is declared reached through `{parent}` and has no call site \
                         in its own file either.",
                        guard.ident, guard.defined_in
                    ));
                }
                match REGISTRY.iter().find(|g| g.ident == parent) {
                    None => failures.push(format!(
                        "  {} names `{parent}` as the guard that reaches it, and `{parent}` has \
                         no row. A chain that leaves the census is not a chain.",
                        guard.ident
                    )),
                    Some(p) if matches!(p.status, Status::Unwired(_)) => failures.push(format!(
                        "  {} is reached only through `{parent}`, which is itself UNWIRED. The \
                         whole chain is dead; reclassify it.",
                        guard.ident
                    )),
                    Some(_) => {}
                }
            }
            Status::Unwired(reason) => {
                if real_outside > 0 {
                    failures.push(format!(
                        "  {} ({}) is filed as UNWIRED but now has {real_outside} live \
                         caller(s) outside its own file.\n    The filed reason was: \
                         {reason}\n    Good news is still a failure here: move the row to \
                         `Status::Wired` and name the callers, so the next reader is not told a \
                         closed gap is open.",
                        guard.ident, guard.defined_in
                    ));
                }
                // A guard with no production caller AND no test caller is not a
                // gap, it is dead code — or the scan is not reading files.
                if !tree.excluded_text.contains(guard.ident) {
                    failures.push(format!(
                        "  {} has no production caller and is not mentioned anywhere in the \
                         tree's test text either. Either it is dead code, or this census is \
                         reading nothing, and those two look identical from a green build.",
                        guard.ident
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "the privacy guard wiring census failed:\n\n{}\n\n\
         Read the module doc before relaxing anything here. A guard with no caller is the \
         defect this campaign has shipped five times; it is invisible to unit tests and to \
         code review, and this is the only thing in the tree that sees it.",
        failures.join("\n")
    );
}

/// The name of the `fn` item a line of code text opens, if it opens one.
fn opened_fn(line: &str) -> Option<String> {
    let t = line.trim_start();
    let after = match t.strip_prefix("fn ") {
        Some(rest) => rest,
        None => t.split_once(" fn ")?.1,
    };
    let name: String = after
        .trim_start()
        .chars()
        .take_while(|ch| is_word(*ch))
        .collect();
    (!name.is_empty()).then_some(name)
}

/// **Private standing is built in two places** (DD-29, DD-30, DD-77; PR-16).
///
/// `bias_set` lets private terms shape a transcript only for a caller whose `Standing`
/// is private, and `Standing`'s field is private, so `Standing::from_checked` is the one
/// way to build such a value. This pins every production call of it to the two functions
/// that check a caller first: `HttpCaller::dictation_standing` (the user action proof or
/// a stated private capability, never a `serve` daemon's operator tier) and the terminal
/// rule of DD-77, `target::cli_bias`. A third call is a door that hands out private
/// standing without either check, which every behavioural test of the two existing doors
/// still passes.
///
/// PR-25, which added the terminal's consent prompt, kept the terminal call in
/// `target::cli_bias`: `crates/biorouter-cli/src/dictation/consent.rs` mints
/// `CaptureConsent` and calls `cli_bias`, and never `from_checked` itself.
#[test]
fn private_standing_is_built_in_two_files() {
    const BIAS: &str = "crates/biorouter/src/dictation/bias.rs";
    let tree = scan_tree();
    let mut defined = false;
    let mut found: Vec<(String, String)> = Vec::new();
    for (rel, lines) in &tree.production {
        for (index, (line_no, text)) in lines.iter().enumerate() {
            let (calls, refs) = occurrences(text, "from_checked");
            if calls + refs == 0 {
                continue;
            }
            if rel == BIAS && defines(text, "from_checked") {
                defined = true;
                continue;
            }
            let within = lines[..=index]
                .iter()
                .rev()
                .find_map(|(_, line)| opened_fn(line))
                .unwrap_or_else(|| format!("no fn before line {line_no}"));
            for _ in 0..calls + refs {
                found.push((rel.clone(), within.clone()));
            }
        }
    }
    assert!(
        defined,
        "the scan did not see `Standing::from_checked` defined in {BIAS}. Either it moved, \
         and this test must follow it, or the walk read nothing, which reports the same \
         empty set as a clean tree."
    );
    found.sort();
    let mut want = vec![
        (SESSION_REACH.to_string(), "dictation_standing".to_string()),
        (
            "crates/biorouter/src/dictation/target.rs".to_string(),
            "cli_bias".to_string(),
        ),
    ];
    want.sort();
    assert_eq!(
        found, want,
        "`Standing::from_checked` is called outside the two functions that check a caller \
         before handing out private standing (file, enclosing fn). A new door must ask \
         `HttpCaller::dictation_standing` or the terminal rule instead of building a \
         `Standing` of its own."
    );
}

// ---------------------------------------------------------------------------
// Models tab, PR 3: Gate A's HTTP body (`bind_chat_provider`) and the write half
// of `/config/set_provider` (`write_default_provider`) can now be called from
// outside their routes. Who may hand the first a standing, and who may adopt a
// person's provider choice after the second, are counted here, so a new caller
// is a design change that turns this binary red rather than a refactor nobody
// notices.

const AGENT_ROUTES: &str = "crates/biorouter-server/src/routes/agent.rs";
const CONFIG_ROUTES: &str = "crates/biorouter-server/src/routes/config_management.rs";

/// Every production mention of `ident` (call or bare reference), as (file,
/// enclosing fn), with its definition in `defined_in` left out. The flag says
/// whether that definition was seen, so a walk that read nothing cannot pass as
/// a clean tree.
fn mentions_by_enclosing_fn(
    tree: &Tree,
    ident: &str,
    defined_in: &str,
) -> (bool, Vec<(String, String)>) {
    let mut defined = false;
    let mut found = Vec::new();
    for (rel, lines) in &tree.production {
        for (index, (line_no, text)) in lines.iter().enumerate() {
            let (calls, refs) = occurrences(text, ident);
            if calls + refs == 0 {
                continue;
            }
            if rel == defined_in && defines(text, ident) {
                defined = true;
                continue;
            }
            let within = lines[..=index]
                .iter()
                .rev()
                .find_map(|(_, line)| opened_fn(line))
                .unwrap_or_else(|| format!("no fn before line {line_no}"));
            for _ in 0..calls + refs {
                found.push((rel.clone(), within.clone()));
            }
        }
    }
    found.sort();
    (defined, found)
}

/// **A bind's standing is the route's own reading of its headers** (models tab,
/// PR 3; DR-16, SD-12).
///
/// `bind_chat_provider` runs Gate A's body for whoever calls it and decides
/// nothing about who is asking: it is handed a `BindStanding`, and DR-16's
/// refusal of an unproven raise is only as good as where that value came from.
/// So:
///
/// 1. the type is named in `routes/agent.rs` and nowhere else;
/// 2. `BindStanding::from_headers` is called once, in `update_agent_provider`,
///    with that route's own `user_action_proof(&headers)` and
///    `is_user_action(&headers)` reads;
/// 3. there is no other way to make one: the `impl` has no second function that
///    returns one, no struct literal is written outside `from_headers`, and the
///    type derives no `Default`.
///
/// PR 4 adds `from_approved_card(ProvenApproval)` for the models host, and this
/// test is where that second constructor is declared.
#[test]
fn bind_standing_is_built_only_from_the_routes_headers() {
    let tree = scan_tree();

    let mut elsewhere = Vec::new();
    for (rel, lines) in &tree.production {
        if rel == AGENT_ROUTES {
            continue;
        }
        for (line_no, text) in lines {
            let (calls, refs) = occurrences(text, "BindStanding");
            if calls + refs > 0 {
                elsewhere.push(format!("{rel}:{line_no}"));
            }
        }
    }
    assert!(
        elsewhere.is_empty(),
        "`BindStanding` is named outside {AGENT_ROUTES}: {elsewhere:?}. A bind's standing is \
         evidence of who asked; a new door that builds one needs its own constructor, \
         declared here."
    );

    let lines = tree
        .production
        .get(AGENT_ROUTES)
        .unwrap_or_else(|| panic!("{AGENT_ROUTES} is not in the production tree"));
    let text: String = lines
        .iter()
        .map(|(_, t)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    // 2. The one call. `native_client::from_headers` is a different function
    //    that shares the name, and is recognised by its path.
    let mut defined = 0usize;
    let mut callers: Vec<String> = Vec::new();
    let mut strays: Vec<String> = Vec::new();
    for (index, (line_no, line)) in lines.iter().enumerate() {
        let (calls, refs) = occurrences(line, "from_headers");
        if calls + refs == 0 {
            continue;
        }
        if defines(line, "from_headers") {
            defined += 1;
            continue;
        }
        if line.contains("native_client::from_headers") {
            continue;
        }
        if line.contains("BindStanding::from_headers(") && calls == 1 && refs == 0 {
            let within = lines[..=index]
                .iter()
                .rev()
                .find_map(|(_, l)| opened_fn(l))
                .unwrap_or_else(|| format!("no fn before line {line_no}"));
            callers.push(within);
        } else {
            strays.push(format!("{AGENT_ROUTES}:{line_no}"));
        }
    }
    assert_eq!(
        defined, 1,
        "the scan did not see `BindStanding::from_headers` defined exactly once in \
         {AGENT_ROUTES}. Either it moved, and this test must follow it, or the walk read \
         nothing, which reports the same empty set as a clean tree."
    );
    assert!(
        strays.is_empty(),
        "`from_headers` is reached other than as `BindStanding::from_headers(` or \
         `native_client::from_headers`: {strays:?}"
    );
    assert_eq!(
        callers,
        vec!["update_agent_provider".to_string()],
        "`BindStanding::from_headers` is called outside `update_agent_provider`. Its two \
         arguments are that request's own proof reads; anywhere else they are somebody \
         else's request, or no request at all."
    );
    let route: String = function_text(&tree, AGENT_ROUTES, "fn update_agent_provider(")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        route.contains(
            "BindStanding::from_headers(user_action_proof(&headers),is_user_action(&headers))"
        ),
        "`update_agent_provider` no longer builds the standing from its own \
         `user_action_proof(&headers)` and `is_user_action(&headers)`, so DR-16's refusal is \
         keyed on something other than the request it refuses"
    );

    // 3. No other way to make one.
    let impl_start = text
        .find("impl BindStanding {")
        .expect("`impl BindStanding` is no longer in routes/agent.rs");
    let impl_text = {
        let open = impl_start
            + text
                .get(impl_start..)
                .and_then(|rest| rest.find('{'))
                .expect("`impl BindStanding` has no body");
        let mut depth = 0usize;
        let mut end = text.len();
        for (at, ch) in text.get(open..).unwrap_or_default().char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + at + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        text.get(impl_start..end).unwrap_or_default()
    };
    let makers: Vec<String> = impl_text
        .lines()
        .filter(|line| line.contains("-> Self") || line.contains("-> BindStanding"))
        .filter_map(opened_fn)
        .collect();
    assert_eq!(
        makers,
        vec!["from_headers".to_string(), "from_approved_card".to_string()],
        "`impl BindStanding` returns a standing from something other than `from_headers` and \
         `from_approved_card`"
    );
    // 4. The second constructor (Models PR 4): built only from a `ProvenApproval`, which
    //    `resolve_matching` alone mints, and only by `bind_chat_from_approved_card`, which
    //    only the Model setup host calls.
    let mut approved_callers: Vec<String> = Vec::new();
    for (index, (_, line)) in lines.iter().enumerate() {
        if line.contains("BindStanding::from_approved_card(") {
            approved_callers.push(
                lines[..=index]
                    .iter()
                    .rev()
                    .find_map(|(_, l)| opened_fn(l))
                    .unwrap_or_default(),
            );
        }
    }
    assert_eq!(
        approved_callers,
        vec!["bind_chat_from_approved_card".to_string()],
        "`BindStanding::from_approved_card` is called outside `bind_chat_from_approved_card`"
    );
    let card_signature: String = function_text(&tree, AGENT_ROUTES, "fn from_approved_card(")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        card_signature.contains("fnfrom_approved_card(approval:ProvenApproval)->Self"),
        "`from_approved_card` no longer takes exactly one `ProvenApproval`"
    );
    let mut bind_callers: Vec<String> = Vec::new();
    for (rel, lines) in &tree.production {
        for (index, (_, line)) in lines.iter().enumerate() {
            if line.contains("bind_chat_from_approved_card(")
                && !defines(line, "bind_chat_from_approved_card")
            {
                bind_callers.push(format!(
                    "{rel}::{}",
                    lines[..=index]
                        .iter()
                        .rev()
                        .find_map(|(_, l)| opened_fn(l))
                        .unwrap_or_default()
                ));
            }
        }
    }
    assert_eq!(
        bind_callers.len(),
        1,
        "`bind_chat_from_approved_card` has callers other than the Model setup host: \
         {bind_callers:?}"
    );
    assert!(
        bind_callers[0].starts_with("crates/biorouter-server/src/routes/models_tools/"),
        "`bind_chat_from_approved_card` is called outside the Model setup host: {bind_callers:?}"
    );
    let literals = text.matches("BindStanding {").count()
        - text.matches("struct BindStanding {").count()
        - text.matches("impl BindStanding {").count();
    assert_eq!(
        literals, 0,
        "a `BindStanding {{ .. }}` literal is written outside its constructor"
    );
    let from_headers = function_text(&tree, AGENT_ROUTES, "fn from_headers(");
    let from_approved_card = function_text(&tree, AGENT_ROUTES, "fn from_approved_card(");
    assert_eq!(
        impl_text.matches("Self {").count(),
        from_headers.matches("Self {").count() + from_approved_card.matches("Self {").count(),
        "`impl BindStanding` writes a `Self {{ .. }}` literal outside its two constructors"
    );
    let at = text
        .find("struct BindStanding {")
        .expect("the struct definition");
    // From the start of the definition's line upwards, over its attributes and
    // its doc comment (blanked by the lexer) to the item before it.
    let line_start = text
        .get(..at)
        .and_then(|before| before.rfind('\n'))
        .unwrap_or(0);
    let attributes: Vec<&str> = text
        .get(..line_start)
        .unwrap_or_default()
        .lines()
        .rev()
        .take_while(|line| {
            let t = line.trim_start();
            t.is_empty() || t.starts_with('#')
        })
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(
        attributes.iter().any(|line| line.contains("derive(")),
        "the scan found no attributes on `BindStanding`, so it cannot tell whether one \
         derives `Default`"
    );
    assert!(
        attributes.iter().all(|line| !line.contains("Default")),
        "`BindStanding` derives `Default`, a standing nobody read: {attributes:?}"
    );
}

/// **Only the three provider routes adopt a person's provider choice** (SD-18;
/// models tab, PR 3).
///
/// After a provider route writes capability keys for a person it admitted,
/// `adopt_person_provider_choice` moves SD-12's launch pin
/// (`launch::adopt_person_choice`) and SD-10's served standing
/// (`auth::adopt_served_operator_capability`) to that choice. Both are
/// process-wide and both widen what a keyless daemon trusts, so they are pinned
/// to the one function that asks `is_provider_choice_proven` first, and it to
/// the three routes that wrote the keys: upsert, remove and set_provider.
///
/// `write_default_provider`, the write half of `set_config_provider`, adopts
/// nothing, and has two callers: that route and PR 4's `set_default`, the
/// models capability's card answered in a chat, which must move neither the
/// pin nor the standing.
#[test]
fn only_the_provider_routes_adopt() {
    const MODELS_TOOLS: &str = "crates/biorouter-server/src/routes/models_tools/mod.rs";
    let tree = scan_tree();
    let routes = |names: &[&str]| -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = names
            .iter()
            .map(|name| (CONFIG_ROUTES.to_string(), (*name).to_string()))
            .collect();
        out.sort();
        out
    };

    let (defined, found) =
        mentions_by_enclosing_fn(&tree, "adopt_person_provider_choice", CONFIG_ROUTES);
    assert!(
        defined,
        "the scan did not see `adopt_person_provider_choice` defined in {CONFIG_ROUTES}"
    );
    assert_eq!(
        found,
        routes(&["remove_config", "set_config_provider", "upsert_config"]),
        "`adopt_person_provider_choice` is called outside the three provider routes (file, \
         enclosing fn). Adopting moves SD-12's launch pin and SD-10's served standing; a new \
         caller is a new way for a keyless daemon to trust a provider, and needs a record."
    );

    for (ident, defined_in) in [
        (
            "adopt_person_choice",
            "crates/biorouter-server/src/launch.rs",
        ),
        (
            "adopt_served_operator_capability",
            "crates/biorouter-server/src/auth.rs",
        ),
    ] {
        let (defined, found) = mentions_by_enclosing_fn(&tree, ident, defined_in);
        assert!(
            defined,
            "the scan did not see `{ident}` defined in {defined_in}"
        );
        assert_eq!(
            found,
            routes(&["adopt_person_provider_choice"]),
            "`{ident}` is called outside `adopt_person_provider_choice`, which is the one \
             function that asks `is_provider_choice_proven` before it moves anything"
        );
    }

    let (defined, found) = mentions_by_enclosing_fn(&tree, "write_default_provider", CONFIG_ROUTES);
    assert!(
        defined,
        "the scan did not see `write_default_provider` defined in {CONFIG_ROUTES}"
    );
    let mut expected = routes(&["set_config_provider"]);
    expected.push((MODELS_TOOLS.to_string(), "set_default".to_string()));
    expected.sort();
    assert_eq!(
        found, expected,
        "`write_default_provider` has a caller other than `/config/set_provider` and the \
         models capability's `set_default`. Declare it here, and keep it from adopting: only \
         the three routes above move the pin."
    );
    let set_default = function_text(&tree, MODELS_TOOLS, "fn set_default(");
    assert!(
        set_default.contains("write_default_provider") && !set_default.contains("adopt_"),
        "the models capability's `set_default` must write through `write_default_provider` \
         and adopt nothing: a card answered in a chat is not a provider route"
    );
    let write = function_text(&tree, CONFIG_ROUTES, "fn write_default_provider(");
    assert!(
        !write.contains("adopt_"),
        "`write_default_provider` adopts; it must write the two keys and nothing else"
    );
}

/// **The person in the served page is admitted only where a record says so** (SD-18 to
/// SD-25).
///
/// `auth::served_person_present` reads the served document's `HttpOnly` cookie and the
/// Fetch Metadata of a same-origin page script. A function that asks it admits the person
/// in a `biorouter serve` page on a daemon that holds no key, which SD-18 forbids without a
/// record. Each production caller below has one: SD-18's provider proof
/// (`provider_choice_proof`), SD-19's update (`from_the_page`), SD-20's dictation history
/// (`http_caller`'s `served_person` field), SD-21's skill updates and package removal
/// (`a_person_asked`, `brxt_uninstall`), SD-23's window report (`report_surface`),
/// SD-24's fixed artifact repair (`reply`) and SD-25's looks under a figure
/// (`the_person_asks`). The definition itself is the first row.
#[test]
fn the_served_person_is_admitted_only_where_a_record_says() {
    const REPLY: &str = "crates/biorouter-server/src/routes/reply.rs";
    let tree = scan_tree();
    let mut expected: Vec<(String, String)> = [
        (SERVER_AUTH, "served_person_present"),
        (SERVER_AUTH, "provider_choice_proof"),
        (REPLY, "reply"),
        (
            "crates/biorouter-server/src/routes/figures.rs",
            "the_person_asks",
        ),
        (
            "crates/biorouter-server/src/routes/serve_update.rs",
            "from_the_page",
        ),
        (
            "crates/biorouter-server/src/routes/session_reach.rs",
            "http_caller",
        ),
        (
            "crates/biorouter-server/src/routes/settings.rs",
            "report_surface",
        ),
        (
            "crates/biorouter-server/src/routes/shell.rs",
            "brxt_uninstall",
        ),
        (
            "crates/biorouter-server/src/routes/skills.rs",
            "a_person_asked",
        ),
    ]
    .iter()
    .map(|(file, within)| (file.to_string(), within.to_string()))
    .collect();
    expected.sort();
    assert_eq!(
        lines_naming(&tree, "served_person_present("),
        expected,
        "`served_person_present` is asked outside the functions whose admission of the person \
         in the served page a serve decision records (file, enclosing fn). A new caller admits \
         that person on a new route: write its SD record in docs/deployment/serve-decisions.md \
         and add its row here."
    );
    // A function-level census alone would miss the page proof moving from
    // the fixed repair check to the general subagent admission in this route.
    let reply: String = function_text(&tree, REPLY, "pub async fn reply(")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(reply.matches("served_person_present(").count(), 1);
    assert!(
        reply.contains("letproof=user_action_proof(&headers);letuser_action=proof==UserActionProof::Proven;")
            && reply.contains(concat!(
                "if!valid_reply_input(&request.user_message,||matchproof{",
                "UserActionProof::Proven=>true,UserActionProof::Unproven=>false,",
                "UserActionProof::NoKeyInstalled=>{!biorouter_server::launch::expected_a_user_action_key()",
                "&&biorouter_server::auth::served_person_present(&headers)}",
                "}){returninvalid_reply_input();"
            )),
        "SD-24 only permits page identity for the fixed repair on a keyless daemon"
    );
}

// ---------------------------------------------------------------------------
// Agent settings S2: the configuration routes' gates, the master switch's
// confirmed change and the mixing policy's write moved out of
// `routes/config_management.rs`, into `settings::write_gate`,
// `privacy::master_switch::apply` and `privacy::mixing::apply`, so the settings
// capability can call the same owners. Each takes a `WriteStanding`, and what a
// standing says is only as good as where it was made, so who may make one, and
// who may call the writers it admits, are counted here.

const WRITE_GATE: &str = "crates/biorouter/src/settings/write_gate.rs";
const SERVER_AUTH: &str = "crates/biorouter-server/src/auth.rs";
const USAGE_ROUTES: &str = "crates/biorouter-server/src/routes/usage.rs";
const MASTER_SWITCH: &str = "crates/biorouter/src/privacy/master_switch.rs";
const MIXING: &str = "crates/biorouter/src/privacy/mixing.rs";
// Agent settings S3, Part B: the settings host's daemon gate and its records.
const SETTINGS_APPLIERS: &str = "crates/biorouter/src/settings/appliers.rs";
const SETTINGS_RECORDS: &str = "crates/biorouter/src/settings/records.rs";
const SERVER_SETTINGS_RECORDS: &str =
    "crates/biorouter-server/src/routes/settings_tools/records.rs";
const DICTIONARY_ROUTES: &str = "crates/biorouter-server/src/routes/dictionary.rs";
const DICTATION_HISTORY_ROUTES: &str = "crates/biorouter-server/src/routes/dictation_history.rs";

/// Every production line in the tree containing `needle`, as (file, enclosing
/// fn), skipping lines whose code defines a function.
fn lines_naming(tree: &Tree, needle: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (rel, lines) in &tree.production {
        for (index, (line_no, text)) in lines.iter().enumerate() {
            for _ in 0..text.matches(needle).count() {
                let within = lines[..=index]
                    .iter()
                    .rev()
                    .find_map(|(_, line)| opened_fn(line))
                    .unwrap_or_else(|| format!("no fn before line {line_no}"));
                found.push((rel.clone(), within));
            }
        }
    }
    found.sort();
    found
}

/// **A configuration write's standing is its own request's proof reads**
/// (agent settings S2; DR-16, SD-18).
///
/// `config_write_refusal`, `master_switch::apply`, `mixing::apply` and
/// `write_usage_limits` decide nothing about who is asking: each is handed a
/// `WriteStanding`, and DR-16's refusal of an unproven capability write, DR-19's
/// of an unproven mixing change and the usage limits' proof are only as good as
/// where that value came from. So:
///
/// 1. `WriteStanding::from_request_proofs` is called once, in
///    `auth::write_standing`, with that function's own `is_user_action(headers)`
///    and `provider_choice_reader(headers)`;
/// 2. there is no other way to make one but the settings capability's: the
///    `impl` has no third function that returns one, no struct literal is
///    written outside the two, and the type derives no `Default`;
/// 3. `write_standing` is called by the four doors that read these proofs from
///    their headers before the move, and `provider_choice_reader` by it and by
///    the custom-provider update, which read the same answer before the move;
/// 4. S3's second constructor, `WriteStanding::from_settings`, takes nothing but
///    a settings `Standing` (whose person token
///    `person_approved_is_minted_only_where_the_design_says` pins), and is called
///    by the settings host's stores and gate alone: the daemon's config gate,
///    the two privacy records and the usage limits' record.
#[test]
fn write_standing_is_built_only_from_a_requests_proofs() {
    let tree = scan_tree();

    // 1. The one call, with the request's own reads.
    let (defined, found) = mentions_by_enclosing_fn(&tree, "from_request_proofs", WRITE_GATE);
    assert!(
        defined,
        "the scan did not see `from_request_proofs` defined in {WRITE_GATE}. Either it moved, \
         and this test must follow it, or the walk read nothing, which reports the same empty \
         set as a clean tree."
    );
    assert_eq!(
        found,
        vec![(SERVER_AUTH.to_string(), "write_standing".to_string())],
        "`WriteStanding::from_request_proofs` is called outside `auth::write_standing` (file, \
         enclosing fn). Its two arguments are a request's own proof reads; anywhere else they \
         are somebody else's request, or no request at all."
    );
    // rustfmt ends a wrapped argument list with a comma, so the comparison drops
    // a comma that closes a call; the arguments and their order still have to
    // match.
    let built: String = function_text(&tree, SERVER_AUTH, "pub fn write_standing(")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .replace(",)", ")");
    assert!(
        built.contains(
            "WriteStanding::from_request_proofs(is_user_action(headers),provider_choice_reader(headers))"
        ),
        "`write_standing` no longer builds the standing from its own `is_user_action(headers)` \
         and `provider_choice_reader(headers)`: {built}"
    );
    let reader: String = function_text(&tree, SERVER_AUTH, "pub fn provider_choice_reader(")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        reader.contains("matchprovider_choice_proof(headers){UserActionProof::Proven=>None,"),
        "`provider_choice_reader` no longer answers `None` exactly when \
         `provider_choice_proof` is `Proven` (SD-18): {reader}"
    );

    // 2. No other way to make one.
    let text: String = tree
        .production
        .get(WRITE_GATE)
        .unwrap_or_else(|| panic!("{WRITE_GATE} is not in the production tree"))
        .iter()
        .map(|(_, t)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let impl_text = function_text(&tree, WRITE_GATE, "impl WriteStanding {");
    // A signature rustfmt wraps puts `-> Self` on its last line, so the maker is
    // the function opened at or above it.
    let impl_lines: Vec<&str> = impl_text.lines().collect();
    let makers: Vec<String> = impl_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("-> Self") || line.contains("-> WriteStanding"))
        .filter_map(|(at, _)| impl_lines[..=at].iter().rev().find_map(|l| opened_fn(l)))
        .collect();
    assert_eq!(
        makers,
        vec![
            "from_request_proofs".to_string(),
            "from_settings".to_string()
        ],
        "`impl WriteStanding` returns a standing from something other than \
         `from_request_proofs` and `from_settings`"
    );
    let literals = text.matches("WriteStanding {").count()
        - text.matches("struct WriteStanding {").count()
        - text.matches("impl WriteStanding {").count();
    assert_eq!(
        literals, 0,
        "a `WriteStanding {{ .. }}` literal is written outside its constructor"
    );
    let constructor = function_text(&tree, WRITE_GATE, "pub fn from_request_proofs(");
    let from_settings = function_text(&tree, WRITE_GATE, "pub fn from_settings(");
    assert_eq!(
        impl_text.matches("Self {").count(),
        constructor.matches("Self {").count() + from_settings.matches("Self {").count(),
        "`impl WriteStanding` writes a `Self {{ .. }}` literal outside `from_request_proofs` \
         and `from_settings`"
    );
    // The settings constructor reads nothing but its standing: one parameter, and the
    // person's proof only for the person's token.
    let compact: String = from_settings
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        compact.contains("pubfnfrom_settings(standing:Standing)->Self{matchstanding{")
            && compact.contains(
                "Standing::Agent=>Self{user_action:false,provider_choice_refused_for:Some(RefusalReader::Agent),}"
            )
            && compact.contains(
                "Standing::PersonApproved(_)=>Self{user_action:true,provider_choice_refused_for:None,}"
            ),
        "`WriteStanding::from_settings` no longer gives the chat's own request no proof and \
         only an approved card the person's: {from_settings}"
    );
    let at = text
        .find("pub struct WriteStanding {")
        .expect("the struct definition");
    let line_start = text
        .get(..at)
        .and_then(|before| before.rfind('\n'))
        .unwrap_or(0);
    let attributes: Vec<&str> = text
        .get(..line_start)
        .unwrap_or_default()
        .lines()
        .rev()
        .take_while(|line| {
            let t = line.trim_start();
            t.is_empty() || t.starts_with('#')
        })
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(
        attributes.iter().any(|line| line.contains("derive(")),
        "the scan found no attributes on `WriteStanding`, so it cannot tell whether one \
         derives `Default`"
    );
    assert!(
        attributes.iter().all(|line| !line.contains("Default")),
        "`WriteStanding` derives `Default`, a standing nobody read: {attributes:?}"
    );

    // 3. Who reads a request into a standing.
    let (defined, found) = mentions_by_enclosing_fn(&tree, "write_standing", SERVER_AUTH);
    assert!(
        defined,
        "the scan did not see `write_standing` defined in {SERVER_AUTH}"
    );
    let mut expected = vec![
        (
            CONFIG_ROUTES.to_string(),
            "check_bundle_secret_write".to_string(),
        ),
        (CONFIG_ROUTES.to_string(), "remove_config".to_string()),
        (CONFIG_ROUTES.to_string(), "upsert_config".to_string()),
        (USAGE_ROUTES.to_string(), "put_usage_limits".to_string()),
    ];
    expected.sort();
    assert_eq!(
        found, expected,
        "`write_standing` is called outside the four doors that read these proofs from their \
         own headers before agent settings S2 (file, enclosing fn). A new door that judges a \
         configuration write needs its row here."
    );
    let (defined, found) = mentions_by_enclosing_fn(&tree, "provider_choice_reader", SERVER_AUTH);
    assert!(
        defined,
        "the scan did not see `provider_choice_reader` defined in {SERVER_AUTH}"
    );
    let mut expected = vec![
        (SERVER_AUTH.to_string(), "write_standing".to_string()),
        (
            CONFIG_ROUTES.to_string(),
            "update_custom_provider".to_string(),
        ),
    ];
    expected.sort();
    assert_eq!(
        found, expected,
        "`provider_choice_reader` is called outside `write_standing` and the custom-provider \
         update (file, enclosing fn). `None` from it is SD-18's admission; a new reader of it \
         is a new door that admits the served person."
    );

    // 4. Who turns a settings standing into a write standing.
    let mut expected = vec![
        (SETTINGS_APPLIERS.to_string(), "refusal".to_string()),
        (
            SETTINGS_RECORDS.to_string(),
            "apply_privacy_tiers".to_string(),
        ),
        (
            SETTINGS_RECORDS.to_string(),
            "apply_mixing_policy".to_string(),
        ),
        (SERVER_SETTINGS_RECORDS.to_string(), "write".to_string()),
        (
            SERVER_SETTINGS_RECORDS.to_string(),
            "door_asks_person".to_string(),
        ),
    ];
    expected.sort();
    assert_eq!(
        lines_naming(&tree, "WriteStanding::from_settings("),
        expected,
        "`WriteStanding::from_settings` is called outside the settings host's gate and stores \
         (file, enclosing fn). A settings standing is evidence only inside a settings change; a \
         new caller needs its row here."
    );
    // Its own definition is the one other line in the settings files that names it.
    let mut with_definition = expected.clone();
    with_definition.push((WRITE_GATE.to_string(), "from_settings".to_string()));
    with_definition.sort();
    assert_eq!(
        lines_naming(&tree, "from_settings(")
            .into_iter()
            .filter(|(file, _)| file.contains("/settings"))
            .collect::<Vec<_>>(),
        with_definition,
        "`from_settings` is named without its type in the settings files, so a call could \
         reach it under another name"
    );
}

/// **The privacy switch and the mixing policy are written by their owners, for
/// one route** (agent settings S2; Task 30 measure (3), DR-22, DR-27).
///
/// The confirmed change of the master switch (the sign-in, the record, the live
/// value and the report) is `master_switch::apply`, and the mixing policy's is
/// `mixing::apply`. Before S2 both bodies were inline in `upsert_config`, the one
/// HTTP door behind the typed phrase and the proof. So:
///
/// 1. the live switch has two production writers: start-up's
///    `load_privacy_tiers_from_config` and `master_switch::apply`;
/// 2. the record's Settings door, `write_for`, is called by `apply` alone;
/// 3. each `apply` is called by `upsert_config` and by the settings host's record
///    for it (agent settings S3, Part B: `apply_privacy_tiers` and
///    `apply_mixing_policy` in `settings::records`, each after the configuration
///    routes' own `config_write_refusal` for the key), and neither is imported by
///    name, so a bare `apply(` elsewhere cannot be one of them.
#[test]
fn the_switch_and_the_mixing_policy_are_written_by_their_owners_only() {
    const TOGGLE: &str = "crates/biorouter-mcp/src/privacy_toggle.rs";
    const PRIVACY: &str = "crates/biorouter/src/privacy/mod.rs";
    let tree = scan_tree();

    let (defined, found) = mentions_by_enclosing_fn(&tree, "set_privacy_tiers_enabled", TOGGLE);
    assert!(
        defined,
        "the scan did not see `set_privacy_tiers_enabled` defined in {TOGGLE}"
    );
    let mut expected = vec![
        (
            PRIVACY.to_string(),
            "load_privacy_tiers_from_config".to_string(),
        ),
        (MASTER_SWITCH.to_string(), "apply".to_string()),
    ];
    expected.sort();
    assert_eq!(
        found, expected,
        "the live privacy switch has a production writer other than the start-up load and \
         `master_switch::apply` (file, enclosing fn). A third writer moves what every gate \
         reads without the typed phrase, the sign-in or the record."
    );

    let (defined, found) = mentions_by_enclosing_fn(&tree, "write_for", MASTER_SWITCH);
    assert!(
        defined,
        "the scan did not see `write_for` defined in {MASTER_SWITCH}"
    );
    assert_eq!(
        found,
        vec![(MASTER_SWITCH.to_string(), "apply".to_string())],
        "the master switch's record is written by something other than `master_switch::apply` \
         (file, enclosing fn). The record is what the next start-up obeys."
    );

    for (owner, call, record) in [
        (
            MASTER_SWITCH,
            "master_switch::apply(",
            "apply_privacy_tiers",
        ),
        (MIXING, "mixing::apply(", "apply_mixing_policy"),
    ] {
        assert!(
            tree.production
                .get(owner)
                .is_some_and(|lines| lines.iter().any(|(_, t)| defines(t, "apply"))),
            "the scan did not see `apply` defined in {owner}"
        );
        let mut expected = vec![
            (CONFIG_ROUTES.to_string(), "upsert_config".to_string()),
            (SETTINGS_RECORDS.to_string(), record.to_string()),
        ];
        expected.sort();
        assert_eq!(
            lines_naming(&tree, call),
            expected,
            "`{call}` is called outside `upsert_config` and the settings host's record \
             (file, enclosing fn). Its standing is evidence of who asked; a new caller needs a \
             record and a row here."
        );
        // The settings record asks the routes' own chain for the key first, as
        // `upsert_config` does, and only then calls the owner.
        let body = function_text(&tree, SETTINGS_RECORDS, &format!("async fn {record}("));
        let chain = body
            .find("config_write_refusal(")
            .unwrap_or_else(|| panic!("`{record}` does not ask `config_write_refusal`"));
        let owner_at = body.find(call).expect("the owner's call");
        assert!(
            chain < owner_at,
            "`{record}` calls `{call}` before the configuration routes' chain: {body}"
        );
        let path = call.trim_end_matches('(');
        assert_eq!(
            lines_naming(&tree, path),
            lines_naming(&tree, call),
            "`{path}` is named other than as a call, so it can be reached under another name"
        );
    }
    let imports: Vec<(String, String)> = tree
        .production
        .iter()
        .flat_map(|(rel, lines)| {
            lines
                .iter()
                .filter(|(_, t)| {
                    let t = t.trim_start();
                    (t.starts_with("use ") || t.starts_with("pub use "))
                        && (t.contains("master_switch") || t.contains("mixing"))
                        && t.contains("apply")
                })
                .map(move |(_, t)| (rel.clone(), t.trim().to_string()))
        })
        .collect();
    assert!(
        imports.is_empty(),
        "an `apply` of the master switch or the mixing policy is imported by name, so its \
         callers cannot be counted: {imports:?}"
    );
}

/// **The writers S2 lifted out of their routes have two callers each** (agent
/// settings S2 and S3, Part B).
///
/// `write_usage_limits`, `write_dictionary_settings` and
/// `write_dictation_history_settings` are the bodies of `PUT /usage/limits`,
/// `POST /dictionary/settings` and `POST /dictation/history/settings` once each
/// has read who asks: each judges the standing or caller it is handed and
/// nothing else. So each is called by its route, with that route's own reading
/// of its headers, and by the settings host's record for it, with the standing
/// of a settings change (`WriteStanding::from_settings`, or
/// `session_reach::settings_caller`). A third caller hands one of them a
/// standing nobody here has read; it needs a record and a row here.
#[test]
fn the_lifted_writers_are_called_by_their_route_and_their_record_only() {
    let tree = scan_tree();
    for (ident, defined_in, route) in [
        ("write_usage_limits", USAGE_ROUTES, "put_usage_limits"),
        (
            "write_dictionary_settings",
            DICTIONARY_ROUTES,
            "change_dictionary_settings",
        ),
        (
            "write_dictation_history_settings",
            DICTATION_HISTORY_ROUTES,
            "change_dictation_history_settings",
        ),
    ] {
        let (defined, found) = mentions_by_enclosing_fn(&tree, ident, defined_in);
        assert!(
            defined,
            "the scan did not see `{ident}` defined in {defined_in}. Either it moved, and this \
             test must follow it, or the walk read nothing."
        );
        let mut expected = vec![
            (defined_in.to_string(), route.to_string()),
            (SERVER_SETTINGS_RECORDS.to_string(), "write".to_string()),
        ];
        expected.sort();
        assert_eq!(
            found, expected,
            "`{ident}` is named outside its route and the settings host's record for it (file, \
             enclosing fn). It decides nothing about who asks; a new caller hands it a standing \
             nobody has read."
        );
    }
    // The records hand the dictionary and the history the settings caller, built from the
    // change's own standing, and the usage limits the settings standing.
    let records: String = tree
        .production
        .get(SERVER_SETTINGS_RECORDS)
        .unwrap_or_else(|| panic!("{SERVER_SETTINGS_RECORDS} is not in the production tree"))
        .iter()
        .map(|(_, t)| t.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        .collect();
    for call in [
        "usage::write_usage_limits(&WriteStanding::from_settings(standing),&update",
        "dictionary::write_dictionary_settings(&session_reach::settings_caller(standing),request",
        "dictation_history::write_dictation_history_settings(&session_reach::settings_caller(standing),request",
    ] {
        assert!(
            records.contains(call),
            "the settings record no longer calls `{call}` with the change's own standing"
        );
    }
}

/// Gate H for model checks: a check builds a provider of the target it names,
/// outside any chat, so it binds no session and folds into no tier. That holds
/// only while every provider a check builds comes from ONE function,
/// `model_setup::checks::build_for_check`, which builds what the Models page
/// row names and nothing a model chose. This census counts its call sites and
/// refuses a provider constructor anywhere else under `model_setup/`, so a
/// second construction path (one that could build a provider for a chat, or
/// from a name the model wrote) cannot appear unseen. It adds no
/// `CallCapability::sample` site: a check is not a tool call.
#[test]
fn model_checks_build_providers_in_one_place() {
    const CHECKS: &str = "crates/biorouter/src/model_setup/checks.rs";
    const SIGNATURE: &str = "pub async fn build_for_check(";
    let tree = scan_tree();

    // The definition plus its four callers in checks.rs (the API chat path,
    // Ollama, Llama Server and the coding agents), and the provider credential
    // card's candidate check in credentials.rs, which builds the provider with
    // the typed values overlaid before anything is saved (Models PR 4).
    let measured: BTreeMap<String, usize> = tree
        .production
        .iter()
        .filter_map(|(rel, lines)| {
            let hits: usize = lines
                .iter()
                .map(|(_, t)| t.matches("build_for_check(").count())
                .sum();
            (hits > 0).then(|| (rel.clone(), hits))
        })
        .collect();
    assert_eq!(
        measured,
        BTreeMap::from([
            (CHECKS.to_string(), 5),
            (
                "crates/biorouter/src/model_setup/credentials.rs".to_string(),
                1
            ),
        ]),
        "the places a model check builds a provider changed. A new caller of \
         `build_for_check` needs a reason here; a caller outside model_setup/ is a second \
         door for checks, which the routes and the CLI must not grow"
    );

    let body = function_text(&tree, CHECKS, SIGNATURE);
    let constructors = [
        "create_with_default_model(",
        "create_with_named_model(",
        "providers::create(",
        "::from_env(",
    ];
    // The control: the body holds the constructors this census looks for, so
    // a scan that read nothing cannot pass.
    for needle in [
        "create_with_default_model(",
        "providers::create(",
        "::from_env(",
    ] {
        assert!(
            body.contains(needle),
            "`build_for_check` no longer contains `{needle}`; this census would be scanning \
             for spellings nothing uses"
        );
    }
    let mut offenders = Vec::new();
    for (rel, lines) in &tree.production {
        if !rel.starts_with("crates/biorouter/src/model_setup/") {
            continue;
        }
        let text: String = lines
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let outside = if rel == CHECKS {
            text.replacen(&body, "", 1)
        } else {
            text
        };
        for needle in constructors {
            if outside.contains(needle) {
                offenders.push(format!("{rel}: {needle}"));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a provider is constructed under model_setup/ outside `build_for_check`: {offenders:?}"
    );
}

/// Only the chat bridge, workflow bridge and foreground shell door may mint a
/// lease. Each carries the capability already decided by its calling path.
#[test]
fn tool_bridge_grants_and_issuance_have_no_extra_paths() {
    const AGENT: &str = "crates/biorouter/src/agents/agent.rs";
    const TURN: &str = "crates/biorouter/src/providers/tool_turn.rs";
    const DOOR: &str = "crates/biorouter/src/agents/tool_door.rs";
    const BRIDGE: &str = "crates/biorouter/src/providers/coding_agent/bridge.rs";

    let tree = scan_tree();
    let compact = |src: &str| {
        src.chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .replace(",)", ")")
    };
    let rows = [
        (
            AGENT,
            "async fn create_coding_agent_bridge_lease(",
            "async fn create_coding_agent_bridge_lease(",
            "BridgeGrant::new(session.clone(),self.config.biorouter_mode.handle(),Arc::new(dispatch),Arc::clone(&self.tool_inspection_manager),capability,",
            "coding_agent_bridge::issue(grant)",
        ),
        (
            TURN,
            "async fn run_bridged(",
            "async fn run_bridged(",
            "BridgeGrant::new(self.session.clone(),self.mode,Arc::clone(&self.dispatcher),Arc::clone(&self.inspections),self.capability,",
            "bridge::issue(grant)",
        ),
        (
            DOOR,
            "async fn build_grant(",
            "async fn issue_for_shell(",
            "BridgeGrant::door(session.clone(),mode,Arc::new(dispatcher),inspections,cap,",
            "bridge::issue(grant)",
        ),
    ];
    for (file, build, issue, constructor, issuance) in rows {
        assert!(
            compact(&function_text(&tree, file, build)).contains(constructor),
            "{file}: `{build}` must pass its inherited capability into the grant"
        );
        assert!(
            compact(&function_text(&tree, file, issue)).contains(issuance),
            "{file}: `{issue}` must issue the grant it just built"
        );
    }

    let chat = compact(&function_text(&tree, AGENT, "async fn issue_tool_bridge("));
    assert!(
        chat.contains("self.create_coding_agent_bridge_lease(session,dispatch,plan.capability,"),
        "the chat bridge must carry its plan's sampled capability"
    );

    let shell = compact(&function_text(
        &tree,
        AGENT,
        "async fn issue_shell_tool_door(",
    ));
    assert!(
        shell.contains(
            "tool_door::issue_for_shell(session,cap,self.config.biorouter_mode.handle(),"
        ),
        "the shell bridge must carry the admitted capability and live mode handle"
    );

    let leaf = compact(&function_text(
        &tree,
        AGENT,
        "async fn dispatch_tool_call_after_sidecar(",
    ));
    assert!(
        leaf.contains("self.issue_shell_tool_door(session,cap,&cancel)"),
        "the leaf must forward the same capability it uses to dispatch the shell"
    );
    let shell_issuance = compact(&function_text(&tree, DOOR, "async fn issue_for_shell("));
    assert!(
        shell_issuance.contains("letgrant=build_grant(session,cap,mode,cancel,manager,"),
        "the shell issuer must forward the leaf's capability to the builder"
    );
    let shell_builder = compact(&function_text(&tree, DOOR, "async fn build_grant("));
    assert!(
        shell_builder.contains("roster(manager,&session.id,cap,frontend_tool_names,clamp)"),
        "Gate E must use the same capability as the grant"
    );
    let door_dispatch = compact(&function_text(&tree, DOOR, "async fn dispatch("));
    assert!(
        door_dispatch
            .contains("self.manager.dispatch_tool_call(session_id,call,capability,cancel)"),
        "Gate C must use the capability carried by the grant"
    );

    let door_constructor = compact(&function_text(&tree, BRIDGE, "fn door("));
    assert!(
        door_constructor.contains(
            "Self::new(session,mode,dispatcher,inspections,capability,tools,Conversation::empty(),"
        ),
        "the Door constructor must preserve its inherited capability"
    );

    // Count references as well as calls, so aliasing a constructor or the
    // issuer cannot create a new path outside the three rows.
    let constructs = regex::Regex::new(r"\bBridgeGrant\s*(?:::|\{|\bas\b|=)").unwrap();
    let issues = regex::Regex::new(r"\bissue\s*(?:\(|\bas\b|[,}])|::\s*issue\s*;").unwrap();
    let count = |pattern: &regex::Regex| -> BTreeMap<&str, usize> {
        tree.production
            .iter()
            .filter_map(|(file, lines)| {
                let text = lines
                    .iter()
                    .map(|(_, line)| line.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let hits = pattern.find_iter(&text).count();
                (hits != 0).then_some((file.as_str(), hits))
            })
            .collect()
    };
    // The constructor census counts both the shell builder's return type
    // followed by its body and the constructor call inside.
    assert!(
        shell_builder.contains(")->BridgeGrant{"),
        "the shell grant builder must account for one BridgeGrant reference in its signature"
    );
    assert_eq!(
        count(&constructs),
        BTreeMap::from([(AGENT, 1), (BRIDGE, 2), (DOOR, 2), (TURN, 1)]),
        "unexpected BridgeGrant construction or reference (bridge.rs has the struct and impl)"
    );
    let shell_builder_ref = regex::Regex::new(r"\bbuild_grant\b").unwrap();
    assert_eq!(
        count(&shell_builder_ref),
        BTreeMap::from([(DOOR, 2)]),
        "only the shell issuer may reach the shell grant builder in production"
    );
    let internal_issuer = regex::Regex::new(r"\bissue_at_base\b").unwrap();
    assert_eq!(
        count(&internal_issuer),
        BTreeMap::from([(BRIDGE, 2)]),
        "only bridge::issue may reach the bridge registry's insertion path"
    );
    let shell_issuer = regex::Regex::new(r"\bissue_for_shell\b").unwrap();
    assert_eq!(
        count(&shell_issuer),
        BTreeMap::from([(AGENT, 1), (DOOR, 1)]),
        "only the agent's shell dispatch may reach tool_door::issue_for_shell"
    );
    assert_eq!(
        count(&issues),
        BTreeMap::from([(AGENT, 1), (BRIDGE, 1), (DOOR, 1), (TURN, 1)]),
        "unexpected bridge issuer reference (bridge.rs has the issuer definition)"
    );
}
