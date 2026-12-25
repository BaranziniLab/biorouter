//! Issue #56 Task 58 / [#47]: how far a caller reaches into a session it merely
//! *named*.
//!
//! ⚠ **`session_id` is a request parameter, not a credential.** Authorization is
//! one daemon-wide shared secret and the daemon has no principal, so no
//! session-scoped route can tell whether the caller has any relationship to the
//! session it addresses. AR-11 measured that secret to be recoverable by the
//! agent, so a public-tier agent could recover it and then read a private chat's
//! transcript, or run a turn inside it — defeating every tier gate without
//! touching one.
//!
//! ⚠ **This module does NOT fix [#47], and nothing here should be read as
//! claiming it does.** #47 says in its own words that this is *"a property of
//! the daemon's API surface as a whole, not of one endpoint"*, and the general
//! problem is that the daemon has no principal — an authorization redesign, not
//! a release fix. What this closes is the **privacy slice**: a session-addressing
//! route that reaches a **private** session must be made by a caller whose own
//! capability covers that session, or must carry the user-action proof.
//! #47 stays open with its residual narrowed to, and stated so it cannot be
//! read as smaller than it is:
//!
//! * a caller holding the daemon secret still reaches every **public** session
//!   it can name — that is not a privacy boundary and this gate is deliberately
//!   inert there;
//! * it still reaches every session-addressing route NOT on
//!   [the gated list](self#the-gated-list). `POST /agent/cancel` requires
//!   user-action proof on a daemon that holds a key and is on the list on one
//!   that does not (SD-11); `POST /interrupt` requires the proof on **either**
//!   kind and so is on neither (SD-11a — `routes::reply::steer_refusal` says
//!   why the steer did not move with the Stop); `GET
//!   /sessions/{id}/extensions`, `GET /sessions/{id}/usage`, `PUT
//!   /sessions/{id}/name`, `PUT /sessions/{id}/user_workflow_values` and
//!   `DELETE /sessions/{id}` were open until QA's 2026-09-10 sweep, which
//!   measured the last one deleting a private chat the read refused (F0), and
//!   they are on the list now. `GET /active_work` and `POST
//!   /active_work/{id}/cancel` were open until 2026-09-11. They name no session
//!   id in their path and so enumerate, and every row carries a `title` and
//!   `detail` holding a running job's SHELL COMMAND or TASK PROMPT, which is
//!   content rather than metadata. The list now shows a row only to a caller
//!   that could open the row's chat ([`HttpCaller::lists_work`]). The cancel
//!   resolves its id to that chat and asks [`work_reach`]. A row that names no
//!   chat is answered as a private one. Their SCHEDULED half is closed too, and
//!   had to be: `POST /schedule/{id}/kill` reaches the same kill by the schedule
//!   id, so an ungated twin made the cancel's `sched:` arm bypassable by a
//!   one-word change of URL. It and `GET /schedule/{id}/inspect` now ask
//!   [`work_reach`]; `GET /schedule/list` keeps every row and redacts the
//!   chat-naming FIELDS, because a schedule names chats rather than being one
//!   and an idle schedule names none. ⚠ **`GET /sessions/running` sat on this
//!   list as deliberately open until 2026-09-12, and BOTH halves of the reason
//!   given for it were wrong.** "Ids only" treated a chat's id as metadata when
//!   the sibling `GET /sessions/{id}` refuses to confirm that same id EXISTS —
//!   it answers an unknown id and a private one with one byte-identical
//!   sentence, precisely so that nothing says which chats are there. And the
//!   clause about `biorouter session list` had its dependency backwards: that
//!   client sends its capability header on this request like any other
//!   (`session_watch::DaemonAuth::headers`) and renders liveness only for the
//!   rows `GET /sessions` has already handed it — rows that listing filters by
//!   this same decision — so it never needed the route whole. It needed exactly
//!   the filtered set, which is what it now gets. Driving `biorouter serve` on
//!   2026-09-12 measured what the sentence cost: holding X-Secret-Key alone, the
//!   route returned a private chat's id for as long as that chat held a turn and
//!   dropped it when the turn ended, so polling it timed a private chat's turns
//!   — while `GET /active_work` beside it answered `{"items":[]}` throughout and
//!   `GET /sessions/{that id}` answered 403. It now filters through
//!   [`HttpCaller::lists_work`], the `/active_work` decision, for the reason that
//!   route takes it: this one holds ids rather than rows, so each chat is
//!   resolved, and a turn on a chat this daemon cannot read is answered as a
//!   private chat's. An omitted id is indistinguishable from nothing running.
//!   `GET /sessions/changes` (a watched row's provider, model and tier columns)
//!   sat here as open until 2026-09-14, when a secret-only poll naming a private
//!   chat was measured being handed its provider, model and tier on every
//!   switch. It now reports a change only when `GET /sessions` would show its
//!   chat ([`HttpCaller::lists_session`]), observes only those chats' rows, and
//!   is not answered early by a change it withholds — so how soon a poll returns
//!   says nothing about a chat its caller could not open. Its `revision` still
//!   counts every chat's changes: how many rows moved on the machine, never
//!   which. The schedule WRITES were open until the same day — create, run now,
//!   pause, resume, re-time and delete, and `POST /workflows/schedule` beside
//!   them — and now ask [`schedule_reach`]. `GET /sessions/insights` and `GET
//!   /sessions/activity` (aggregates) remain open.
//!   ⚠ **This bullet listed `POST /agent/resume` as open until 2026-09-04, and
//!   it was wrong** — measured against a live private session, `/agent/resume`
//!   answers 403 without the capability header and 200 with it, because
//!   `resume_agent` has called [`session_reach`] directly since before this
//!   sentence was last touched. A residual that names a route which is in fact
//!   guarded is worse than one that omits it: it invites someone to "close" a
//!   gate that is already there, and it makes the rest of the enumeration read
//!   as measured when it is remembered. The list began as the five
//!   the ruling named, and `/reply` dominates them, but "dominates" is an
//!   argument about capability rather than a proof about every route — which is
//!   how `/export` and `/events` sat outside it while returning the same bytes
//!   as `GET /sessions/{id}`, and how `GET /diagnostics/{id}` sat outside it
//!   afterwards while returning those same bytes *inside a zip*. All three are
//!   on it now, and the third one is why the sentence above is worded as an
//!   enumeration: two sweeps have each ended one route short. **The residual
//!   below is a snapshot of an enumeration, not a proof of completeness**; the only
//!   mechanical part of this is the wiring census
//!   (`crates/biorouter/tests/privacy_guard_wiring.rs`), and even that pins the
//!   guards, not the routes;
//! * both read and write halves of `/knowledge/active` are gated when they name
//!   a session. Machine-wide selection requests name no chat and remain outside
//!   the session boundary;
//! * ~~**`GET /sessions` and `GET /sessions/sidebar` are still open, and they
//!   enumerate wholesale.**~~ **ANSWERED 2026-09-11 (QA M1): they FILTER.** QA
//!   measured `GET /sessions` returning all 5,543 rows — 792 private, each with
//!   id, title, working directory and privacy reason — to a caller the singular
//!   read refuses, which undercut the whole reason [`SESSION_OUT_OF_REACH`] is
//!   one sentence for two answers. The decision this bullet left open is now
//!   made: a listing shows a caller exactly the rows this gate would admit it to
//!   ([`HttpCaller::lists_session`]), so the list is the union of what per-id
//!   probing could learn and nothing more. **Filter, not refuse**: a refused
//!   list would break every client on the public chats the gate is deliberately
//!   inert on. ⚠ **The sidebar's pagination was the second half of this and got
//!   it wrong.** It answered M1 by scanning the unfiltered ordering, dropping
//!   the private rows in Rust and resuming from the position it had reached — so
//!   two continuation values subtracted gave the exact number of private chats
//!   between two visible ones, and because `updated_at` is stamped on every
//!   token written, polling the route reported when a private chat was running.
//!   Since the adversarial review of 2026-09-12 the tier is a **SQL predicate**
//!   and the page resumes from a keyset of the last row it RETURNED, so there is
//!   nothing hidden left to count. `GET /schedule/{id}/sessions` takes the same
//!   filter, and so, since 2026-09-11, does `GET /active_work`. A row of running
//!   work is not a chat, so [`HttpCaller::lists_work`] resolves the chat it
//!   belongs to, and a row that names no chat, or one that cannot be read, is
//!   answered as a private chat's row;
//! * **knowledge bases take the same decision** since the same sweep (QA H2):
//!   every `/knowledge/bases/{id}…` route sits behind [`gate_knowledge_base`],
//!   and `GET /knowledge/bases` and `/knowledge/active` omit what the caller
//!   cannot reach. The target is the base's tier, an absent or malformed id is
//!   [`TargetTier::Unreadable`], and the words are [`KNOWLEDGE_BASE_OUT_OF_REACH`];
//! * a `biorouter serve` daemon's own interface — a request carrying the served
//!   document's cookie — is given its operator's configured tier on those
//!   listing and knowledge-base surfaces, which were open to it before they
//!   were gated, and on NOTHING this function decides ([`HttpCaller`],
//!   `docs/deployment/serve-decisions.md` SD-10);
//! * **the dictation history is the person's** (DD-96, SD-20): its private entries
//!   are listed to the user-action proof and, on a daemon that holds no key, to the
//!   person in the served page (the served document's cookie and the page script's
//!   Fetch Metadata), never to a stated capability or the served operator's tier,
//!   and every `/dictation/history/{id}` route sits behind
//!   [`gate_dictation_history_entry`]. The served person is read by the history's
//!   decisions alone, and never by this function;
//! * **`workspace_read_conversation` was open too, and it is CLOSED — but by a
//!   different instrument, and a reader must not credit this module for it.**
//!   That MCP tool (`crates/biorouter/src/agents/workspace_extension.rs`) used
//!   to load any named session *with messages* and check only
//!   `session_type == Hidden`, so a model read a private transcript through a
//!   tool call, needing no daemon secret at all. It was **not fixable with this
//!   instrument**: a tool call is by definition the model, so it can never carry
//!   a proof of the user, and refusing it for want of one would refuse it
//!   always. It is fixed with §7's `may_read`, which
//!   [`biorouter::privacy::visibility`] ships and which
//!   `workspace_read_conversation`, `workspace_list`, `workspace_send_prompt`
//!   and `workspace_open` now call — comparing the CALLER'S CAPABILITY with the
//!   target's classification instead of asking for a human. Its refusal answers
//!   "private" and "no such conversation" in one sentence, for the same reason
//!   [`SESSION_OUT_OF_REACH`] does. `workspace_close` and `workspace_set_tools`
//!   enforce the same `may_write` rule as `workspace_send_prompt` — which is
//!   the tier and nothing else, the one-hop lineage clause having been
//!   retired; `workspace_watch` is parent-scoped through the
//!   caller's registered background handles rather than an arbitrary session
//!   write;
//! * and the daemon still has no principal, which is the actual subject of #47.
//!
//! # The blast radius is wider than "private chats"
//!
//! `Unreadable` is refused **identically** to `Private`, which Step 4.3 requires:
//! a refusal that answered "no such chat" would be the per-id oracle described
//! above. The consequence is a behaviour change rather than a wording one, and it
//! is bigger than the headline. Over HTTP, on [the gated
//! routes](self#the-gated-list), an unproven caller naming a session this daemon
//! cannot read is refused **whatever tier that session would have had** — an id
//! that never existed, one that was deleted, one a client held across a store
//! reset, one not persisted yet.
//!
//! `biorouter session send <id>` is the concrete case, and it is also the case
//! that **used to be enforced backwards**. The CLI posts `/reply` and can never
//! carry a proof of a human — a terminal is precisely the surface a model with
//! shell access drives — so under a proof-only rule it was refused for a private
//! chat whatever model it was running, while the desktop app was admitted for
//! the same chat *while running the same public model*. The rule the design
//! actually states is `caller capability >= target classification`, which is the
//! rule [`biorouter::privacy::visibility::may_read`] states for the tool surface
//! and the rule Gate A states for a bind; measuring the surface instead of the
//! capability got the answer exactly wrong in both directions.
//!
//! So reach now has **two sufficient conditions**, and this is the one thing to
//! read carefully if you are extending this module:
//!
//! * the caller's capability covers the target — stated on the request as
//!   [`CALLER_PROVIDER_HEADER`] (a provider NAME, resolved to a tier by *this*
//!   daemon's registry, never a tier the caller asserts); or
//! * the request carries the user-action proof, which is how the desktop app
//!   reaches a private chat it has open on a public model.
//!
//! ⚠ **Only REACH moved.** Raising a session's classification and declassifying
//! one still take the user-action proof and nothing else — a capability is a fact
//! about a model, and neither of those is a decision a model may make. Those
//! gates live in `routes/session.rs` and `privacy::declassify`, and this change
//! does not touch them.
//!
//! An unknown session is still answered exactly as a private one is, at every
//! (capability, proof) pair, so the refusal is no more of an oracle than it was.
//!
//! ⚠ The residual is unchanged and is stated in full above: a caller holding the
//! daemon secret can spell any installed provider's name in that header, exactly
//! as it could already reach every public session. The header makes the gate able
//! to express the right rule; it does not make the daemon able to authenticate
//! anyone, which is [#47].
//!
//! # The gated list
//!
//! | Route | Why it is on the list |
//! |---|---|
//! | `POST /reply` | Runs an agent turn, with tools, in the named session. It **strictly dominates** the rest: a caller who can run a turn in a session can already do anything that session can do. A new turn also asks [`new_turn_reach`]: the stored mark is raised by a private model's first turn, so a chat can be marked public while that turn is still to come. |
//! | `GET /sessions/{session_id}` | Returns the transcript. |
//! | `GET /sessions/{session_id}/export` | The **same** transcript: `SessionManager::export_session` is `get_session(id, true)` then `to_string_pretty`. Added by the wiring sweep — an unguarded sibling of the row above, reachable from the generated TS client as `exportSession`. |
//! | `GET /sessions/{session_id}/events` | The same transcript **plus a live tail**: the stream opens with an `UpdateConversation` snapshot of the whole stored conversation. Added by the wiring sweep; it is the route `biorouter session watch <id>` drives. |
//! | `GET /diagnostics/{session_id}` | The same transcript **in a zip**: `generate_diagnostics` writes `session.json` straight from `SessionManager::export_session`, and ships this session's request logs beside it. Added by the second wiring sweep; it is the third route on this list whose entire payload is `get_session(id, true)` under a different name. A caller admitted on a stated private model, without the person's proof, gets the zip without a private chat in it (`routes::status::bundle_scope`), because the terminal asks for the computer's sign-in there. |
//! | `POST /agent/update_working_dir` | Repoints the session at a directory of the caller's choosing and restarts its agent. |
//! | `POST /agent/add_extension` | Attaches tools to the session. |
//! | `GET|POST /knowledge/active` | Reads or repoints the session's knowledge bases and write target. |
//! | `POST /agent/resume` | Loads the session's stored conversation into a live agent. Gates directly, like the rows above. |
//! | `GET /agent/callable_tool_count` | Counts the named session's MODEL-FACING tools, and answers through `get_or_create_agent` — so it CREATES an agent for a session that has none. Added 2026-09-12 by the SD-8 review of #260, which found it with no gate of any kind; the renderer had merely stopped calling it. ⚠ Its sibling `GET /agent/tools` has a row of its own below — QA's M2 sweep gated it for REACH. What stays **deliberate** there is the other question: once a caller is admitted, the list it returns is UNFILTERED, so a person can administer private tools a public model cannot see. |
//! | `POST /agent/continuation/recover` | Resumes a parked continuation in the named session. Gates directly. |
//! | `POST /agent/update_from_session` | Adopts another session's provider configuration. Gates directly. |
//! | `POST /agent/update_provider` · `restart` · `stop` · `remove_extension` | Gate through [`authorize_agent_control`](../agent/fn.authorize_agent_control.html), which calls [`session_reach`] and then reads the row. |
//! | `POST /agent/cancel` · `/agent/continuation/abandon` | Stop and settle the named session's turn. **On a daemon that holds no user-action key only** (serve decision SD-11): there `routes::reply::authorize_turn_control` gates them through the same `authorize_agent_control` as the row above, so a Stop admits exactly the callers `/agent/stop` does. A daemon that holds a key asks them for the proof instead, which reaches every chat. `POST /interrupt` is NOT here: it asks for the proof on both kinds of daemon, so it never reaches this gate — see `routes::reply::steer_refusal`. |
//! | `DELETE /sessions/{session_id}` | QA 2026-09-10 F0: deleted a private chat the read refused, four of four. Gated before the turn is cancelled or anything parked is released. |
//! | `PUT /sessions/{session_id}/name` · `user_workflow_values` | Writes into the chat; the second re-applies its workflow to the live agent. |
//! | `POST /sessions/{session_id}/edit_message`, `editType: edit` | Truncates the chat in place. (`diverge` keeps DR-19's stricter proof gate.) |
//! | `GET /sessions/{session_id}/extensions` · `usage` | The chat's extensions by name (M2's sibling); its usage, whose 200/404 was an existence oracle. |
//! | `GET|PUT /sessions/{session_id}/usage-limit` | The chat's usage limit and what it used (`routes::usage_limit`, through its own `reach_chat`). The PUT also takes the user-action proof on a daemon that holds a key, so a model cannot lift its own limit, and refuses a subagent's chat, which is held to its parent's limit. |
//! | `POST /sessions/{session_id}/figures/{figure_id}/look` | The looks the person picked under a figure of the chat (`routes::figures`, through `usage_limit::reach_chat`), which the chat's model is then told of. Then the user-action proof, or on a daemon that holds no key the person in the served page (SD-25). |
//! | `GET|PUT /sessions/{session_id}/compaction` | Reads the chat's auto-compaction preference after session reach and checks it again in an identity-bound snapshot. The PUT requires session reach, user-action proof, and the issued chat incarnation. Only the matching stored chat can be updated, and writes to subagent chats are refused. |
//! | `GET /agent/tools` | QA M2: a private chat's private-connector tool names, handed to a secret-only caller while `add_extension` on the same chat refused. Like the `callable_tool_count` row above it mints an agent for the chat, so the gate runs first. The empty `session_id` of the settings page names no chat and is not gated. |
//! | `POST /workflows/create` | Loads the chat's whole transcript and returns what a model makes of it. |
//! | `POST /skills/session` | Writes a skill's instructions into the chat's next turn. |
//! | `GET /sessions/{session_id}/decisions` · `/decisions/summary` · `/decisions/{decision_id}` · `GET|PUT /sessions/{session_id}/decision-settings` · `GET|PUT /sessions/{session_id}/decision-chat` · `GET /decisions/models?sessionId=` · `POST /decisions/decide` with a `sessionId` | Decision models (`routes::decisions`, through its one `reach_chat`). The decision log stores what each call was sent, which is the chat's own content, and the settings choose which model reads the chat; the two PUTs also take the user-action proof on a daemon that holds a key, and on a daemon that holds none refuse a subagent's chat with `SUBAGENT_CONTROL_NO_KEY`, and only then ask whether what they turn on can run (422). An ad hoc decision that names a chat is then checked against that chat's tier by the decision service (Gate H). `GET|POST /decisions/models/install` name no chat and are not on this list: they install a model into the Ollama on this computer, and the installer refuses one elsewhere. |
//! | `PUT /sessions/{session_id}/phase-gates/{phase_id}` · `POST …/phase-gates/{phase_id}/decision` · `DELETE …/phase-gates/{phase_id}` | The person's controls over a phase's gate (`routes::decisions`, through the same `reach_chat`), which decides when the chat's delegated work may go on. Then the user-action proof on a daemon that holds a key (`PHASE_GATES_NEED_USER`), the subagent rule on one that holds none, and for a set the gate model's check (422). The answer carries the plan exactly as `GET /sessions/{session_id}/subagents` shows it to the caller, read through that route. |
//! | `POST /knowledge/bases/{id}/ingest-conversation` | Every chat the request names, checked before any is loaded. |
//! | `POST /active_work/{id}/cancel` | Stops one chat's running work: a shell command's process group, a subagent, a detached turn or a scheduled run. The id names the work, so the route resolves it to the owning chat and asks [`work_reach`], which is `session_reach` on that chat. A handle that names nothing, work that names no chat and a schedule that is not running are all refused as a private chat is. |
//! | `POST /schedule/{id}/kill` · `GET /schedule/{id}/inspect` | The same scheduled run by its schedule id, through [`work_reach`] on the chat it is running in. |
//! | `POST /schedule/create` · `POST /schedule/{id}/run_now` · `/pause` · `/unpause` · `PUT /schedule/{id}` · `DELETE /schedule/delete/{id}` · `POST /workflows/schedule` | Create, run, pause, resume, re-time or remove a schedule's WORK, through [`schedule_reach`]: private when a chat the schedule names is, or when the model its runs bind is. A schedule doing public work stays open, as a public chat does; an id that names no schedule is refused as a private one. Added 2026-09-14. |
//!
//! Every row since the 2026-09-10 sweep answers with [`SESSION_OUT_OF_REACH`]
//! as PLAIN TEXT — the bytes `GET /sessions/{session_id}` returns — rather than
//! through the route's own error envelope, so one boundary has one body. The
//! schedule rows answer the same way, in their own subject's words
//! ([`SCHEDULE_OUT_OF_REACH`]), as the knowledge-base gate does in its.
//!
//! ⚠ **Two spellings, one list.** THREE of the rows above reach the gate through
//! a helper rather than by naming it — the `authorize_agent_control` row, the
//! `/agent/cancel` row beside it (through `authorize_turn_control`, into that
//! same helper), and `POST /active_work/{id}/cancel` (through [`work_reach`]) —
//! which is why a scan for the literal `session_reach(` reports those **seven**
//! routes as ungated, and why the ordering test below uses handlers from those
//! files as over-read controls. They are NOT exempt: measured live, each of the
//! `authorize_agent_control` four answers 403 without the capability header and
//! proceeds with it, `tests/turn_control_no_user_key.rs` measures the other two
//! on a keyless daemon, and the `active_work` ordering rows below name
//! `work_reach(`. A future sweep that greps for the call must follow
//! `authorize_agent_control` and `work_reach` too, or it will "discover" seven
//! holes that are not there and, worse, trust the same grep when it reports a
//! real one. The schedule rows are a third spelling of the same kind:
//! [`schedule_reach`] never calls `session_reach` at all, and asks
//! [`target_tier`] and [`refuse_unless_reachable`] itself.
//!
//! # Why `X-User-Action` and not a new mechanism, for the proof half
//!
//! The instrument already exists ([`biorouter_server::auth::user_action_proof`],
//! Task 18A) and it is the right one here for a reason worth writing down: the
//! daemon holds only the **digest**, while the key lives in the Electron main
//! process and is never in the daemon's environment. So the very recoverability
//! AR-11 measured does **not** hand an agent this proof. That asymmetry is the
//! whole reason the mechanism works, and it must not be undone by caching the
//! key daemon-side for convenience.
//!
//! [#47]: https://github.com/BaranziniLab/biorouter/issues/47

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use biorouter::privacy::{ProviderTier, SessionClassification};
use biorouter::security::dictionary_store::{self, store::EntryTier};
use biorouter::session::session_manager::SessionManager;
use biorouter_mcp::knowledge::service::KnowledgeService;
// Issue #56 DR-16. `src/routes/` is compiled into the `biorouterd` binary as
// well as the lib and cannot name `crate::auth`, so this is the shared
// direction — the same import `routes::session` and `routes::knowledge` use.
use biorouter_server::auth::{
    served_operator_capability, served_person_present, user_action_proof, UserActionProof,
};
use std::path::Path;
use std::sync::Arc;

/// The header a Biorouter client names the model it is running under.
///
/// ⚠ **The NAME of a provider, never a tier.** A caller that could send
/// `X-Caller-Tier: private` would be asserting its own answer; a caller that
/// sends `versa_azure` is stating a fact this daemon resolves for itself,
/// against its own installed provider registry
/// ([`biorouter::workflow::privacy::declared_provider_tier`]). A name this
/// install does not publish, an unparseable value and an absent header all
/// resolve to [`ProviderTier::Public`] — the fail-safe side — so the header can
/// only ever be a claim the daemon has independently confirmed is *possible*.
///
/// ⚠ **This is not authentication, and it is not sold as one.** A caller
/// holding the daemon secret can spell any installed provider's name here, and
/// the module header already records that such a caller reaches everything
/// anyway (the daemon has no principal — [#47]). What the header buys is that
/// the gate can express the rule the ruling actually states, *caller capability
/// ≥ target classification*, instead of the proxy it used to enforce.
///
/// ⚠ **It has a prose home now, and it did not before.** The header shipped
/// documented only here, in the source of the gate that reads it — which is
/// exactly the wrong place for its only reader, a person or a program writing
/// automation against the daemon. `docs/deployment/programmatic-session-access.md`
/// is the user-facing page: the fail-safe table, `curl` for the JSON read and the
/// SSE stream, and a per-route audit of what this gate does and does not cover.
/// Keep the two in step — the doc states the resolution rules this function
/// implements, so a change here is a change there.
///
/// ⚠ **That page is where the mechanism lives, and the refusal only points at
/// it.** [`SESSION_OUT_OF_REACH`] names the page and not this header, on
/// purpose: the operator reading the page is not the caller being refused, and
/// a refused public-model caller handed a header to add has been handed the
/// retry that refusal exists to foreclose.
///
/// [#47]: https://github.com/BaranziniLab/biorouter/issues/47
pub const CALLER_PROVIDER_HEADER: &str = "X-Caller-Provider";

/// What a caller with neither the capability nor the user's proof is told when
/// it names a session it may not reach.
///
/// ⚠ **ONE sentence for "that chat is private" and for "there is no such
/// chat", deliberately.** Such a caller must not learn whether a session
/// exists, or anything about it, from the shape of the refusal — otherwise the
/// refusal itself becomes an oracle that enumerates the machine's private chats
/// one id at a time. §14.4's content rule holds: it names the boundary and
/// nothing about the chat — no id, no title, no working directory, no tier.
///
/// It forecloses the retry for the reason every refusal in this feature does: a
/// model that reads a refusal as transient loops on it.
///
/// ⚠ **It names BOTH ways through**, because there are two and a refusal that
/// named one would send half its readers somewhere that cannot help them. The
/// oldest wording said only "this request carried no proof it came from the
/// person at the keyboard", which was the whole defect: a terminal running
/// Versa was told to go and be a human, when what it needed was to be told it
/// already had the capability and merely was not saying so.
///
/// ⚠ **It SIGNPOSTS the programmatic channel; it does not hand out a recipe,
/// and it must never be reworded into one.** A version of this constant shipped
/// that named [`CALLER_PROVIDER_HEADER`], gave an example value that resolves
/// Private on a real install, and told the reader to send it. That is the one
/// direction this arm may not grow. The reader of this 403 is a MODEL far more
/// often than a person; the arm exists to foreclose the retry; and a caller
/// handed a header to add has been handed a way to read itself out of "do not
/// retry as you are", which is the whole force of the sentence above it.
/// `routes/status.rs` states the rule for the arm beside this one in as many
/// words: *a refusal that hands the reader a working command is the opposite
/// move on the adjacent arm*.
///
/// ⚠ **The defect that wording was written against is real, and the signpost is
/// what answers it.** An agent read this refusal end to end, took "reachable
/// from a session running a private model" for a state it had no way to enter,
/// and reported the absence of a channel that has always shipped. So the
/// refusal says the channel exists and names the page that documents it, in the
/// register the keyless arm already uses for its own hint: addressed to whoever
/// operates the daemon, phrased as a setup decision that is theirs rather than
/// this caller's, and placed BEFORE the closing "stop and ask the user" so the
/// last thing a model reads is the stop. The header, an example value and the
/// `curl` live on that page, `docs/deployment/programmatic-session-access.md`,
/// whose reader is an operator rather than the caller being refused.
///
/// ⚠ **The sentence is about the CALLER'S OWN situation and nothing else**,
/// which is the line [`SESSION_REACH_NO_KEY`] already walks and the only line on
/// which this constant may grow. It is fixed text: it does not vary with the
/// target, is not derived from it, and is emitted identically for `Private` and
/// for [`TargetTier::Unreadable`], so the byte-for-byte indistinguishability
/// that keeps this refusal from being a per-id oracle is untouched. Anything
/// that named the chat, even to say the channel would have worked for it, would
/// rebuild the oracle in the act of being helpful.
pub const SESSION_OUT_OF_REACH: &str =
    "That chat is private, or there is no chat with that id. This request was made on a public \
     model and carried no proof it came from the person at the keyboard, and the two answers are \
     deliberately the same so that nothing about the chat is disclosed. Nothing was read and \
     nothing was changed. Do not retry as you are; the same call will be refused again, and no \
     setting, hook or permission mode changes it. A private chat is reachable from a session \
     running a private model, one the institution hosts or one that runs on this machine, or \
     from the desktop app when the person at the keyboard acts. Pointing a program that already \
     runs under such a model at this daemon is a setup decision for whoever operates it, and the \
     Biorouter documentation covers it under 'Reaching a private chat from a script'. If this \
     task genuinely needs that chat, stop and ask the user to open it for you.";

/// …and when this daemon was handed no user-action key at all.
///
/// A separate sentence, per Task 18A's open question 23: reporting "this daemon
/// cannot verify a human" as "you are not a human" sends the person at the
/// keyboard hunting for a permission they can never obtain. `just run-server`, a
/// hand-run `biorouterd agent` and every headless deployment land here, and
/// private sessions are unreachable over HTTP on such a daemon. That is the
/// fail-closed direction open question 23 already accepted, and it must not be
/// softened with an env-var escape — the daemon's environment is exactly what
/// AR-11 measured to be recoverable.
///
/// ⚠ It says nothing about the named chat either, so it is no more of an oracle
/// than [`SESSION_OUT_OF_REACH`]: it separates *credential states of the
/// caller*, which the caller already knows, never *states of the session*.
pub const SESSION_REACH_NO_KEY: &str =
    "This daemon was started without a user-action key, so it cannot verify that a request came \
     from the person at the keyboard, and reaching into a private chat requires that proof. \
     Nothing was read and nothing was changed. This control is unavailable on this daemon; use \
     the desktop app.";

/// [`SESSION_OUT_OF_REACH`] for a knowledge base the caller named — the same
/// decision, from the same function, with the subject's noun changed and
/// nothing else (issue #56, QA 2026-09-10 H2).
///
/// ⚠ **ONE sentence for "that base is private" and for "there is no such
/// base"**, for the reason the chat constant gives. A base's id and name are
/// user-authored content — the plan's Task 10D ruled that directly enumerating
/// them is the content crossing, not a side channel — so a refusal that told a
/// private base from an absent one would enumerate the machine's private bases
/// one guess at a time. The existence oracle AR-5 accepts is a different door
/// (`create_base`'s "already exists") and nothing here widens it.
///
/// ⚠ Every constraint on [`SESSION_OUT_OF_REACH`] binds this one, and the leak
/// guards below are run against both: it names no base, no page and no path; it
/// is fixed text; it signposts the operator page without naming the header; and
/// its last words are the stop.
///
/// ⚠ **The KB tool path says something different, deliberately.** A model
/// calling `kb_read_page` is told [`biorouter_mcp::knowledge::tier::KB_PRIVATE_REFUSAL`]
/// ("switch this chat to a private model"), which is the remedy for a chat. An
/// HTTP caller has no chat to switch; what it has is this daemon's reach rule,
/// the one [`SESSION_OUT_OF_REACH`] states for a chat.
pub const KNOWLEDGE_BASE_OUT_OF_REACH: &str =
    "That knowledge base is private, or there is no knowledge base with that id. This request was \
     made on a public model and carried no proof it came from the person at the keyboard, and the \
     two answers are deliberately the same so that nothing about the knowledge base is disclosed. \
     Nothing was read and nothing was changed. Do not retry as you are; the same call will be \
     refused again, and no setting, hook or permission mode changes it. A private knowledge base \
     is reachable from a session running a private model, one the institution hosts or one that \
     runs on this machine, or from the desktop app when the person at the keyboard acts. Pointing \
     a program that already runs under such a model at this daemon is a setup decision for \
     whoever operates it, and the Biorouter documentation covers it under 'Reaching a private chat \
     from a script'. If this task genuinely needs that knowledge base, stop and ask the user to \
     open it for you.";

/// …and [`SESSION_REACH_NO_KEY`]'s sibling, for a daemon that was handed no
/// user-action key at all — a `biorouter serve` daemon among them (SD-7), whose
/// browser reads this when it is pointed at a private base its operator's tier
/// does not cover.
pub const KNOWLEDGE_BASE_REACH_NO_KEY: &str =
    "This daemon was started without a user-action key, so it cannot verify that a request came \
     from the person at the keyboard, and reaching into a private knowledge base requires that \
     proof. Nothing was read and nothing was changed. This control is unavailable on this daemon; \
     use the desktop app.";

/// [`SESSION_OUT_OF_REACH`] for a SCHEDULE a caller named, or is about to make —
/// the same decision from the same function, with the subject changed and
/// nothing else ([`schedule_reach`]).
///
/// A schedule is not a chat, so the chat's sentence would describe the wrong
/// thing: what makes a schedule's work private is that its runs use a private
/// model or act for a private chat, and the refusal says that much and no more.
///
/// ⚠ **ONE sentence for "that schedule's work is private" and for "there is no
/// such schedule"**, for the reason the chat constant gives. Schedule ids are
/// not secret — `GET /schedule/list` shows every one — but WHICH chat a schedule
/// was made from, or is running in, is exactly what that listing redacts, and a
/// refusal that varied with it would hand the association back one route away.
/// It is fixed text, so it cannot vary with anything.
///
/// ⚠ Every constraint on [`SESSION_OUT_OF_REACH`] binds this one, and the leak
/// guards below are run against it: it names no schedule, chat, model or path;
/// it signposts the operator page without naming the header; and its last words
/// are the stop.
pub const SCHEDULE_OUT_OF_REACH: &str =
    "That schedule's work is private, or there is no schedule with that id. A schedule's work is \
     private when its runs use a private model or act for a private chat. This request was made on \
     a public model and carried no proof it came from the person at the keyboard, and the two \
     answers are deliberately the same so that nothing about the schedule is disclosed. Nothing was \
     run and nothing was changed. Do not retry as you are; the same call will be refused again, \
     and no setting, hook or permission mode changes it. Private scheduled work can be created, \
     run or changed from a session running a private model, one the institution hosts or one that \
     runs on this machine, or from the desktop app when the person at the keyboard acts. Pointing \
     a program that already runs under such a model at this daemon is a setup decision for \
     whoever operates it, and the Biorouter documentation covers it under 'Reaching a private chat \
     from a script'. If this task genuinely needs that schedule changed, stop and ask the user to \
     change it for you.";

/// …and [`SESSION_REACH_NO_KEY`]'s sibling for a schedule, on a daemon that was
/// handed no user-action key at all.
pub const SCHEDULE_REACH_NO_KEY: &str =
    "This daemon was started without a user-action key, so it cannot verify that a request came \
     from the person at the keyboard, and creating, running or changing a schedule whose work is \
     private requires that proof. Nothing was run and nothing was changed. This control is \
     unavailable on this daemon; use the desktop app.";

/// The named session, reduced to the one bit this gate turns on.
///
/// Three states rather than two because the third has to be *represented* in
/// order to be provably answered the same way as `Private`; folding it in at the
/// type level would make the indistinguishability a definition rather than a
/// tested claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetTier {
    /// The row was read, and it is public.
    Public,
    /// The row was read, and it is private.
    Private,
    /// The row could not be read: no such session, a recycled id, a store
    /// error. **Answered exactly as `Private` is.**
    Unreadable,
}

/// A refusal from [`refuse_unless_reachable`].
///
/// Carries a `&'static str` rather than a `String` so the two constants above
/// are the only two things it can ever say — which is what makes "these two
/// inputs produce the identical response" checkable by equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionOutOfReach {
    pub status: StatusCode,
    pub message: &'static str,
}

impl IntoResponse for SessionOutOfReach {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}

impl From<SessionOutOfReach> for super::errors::ErrorResponse {
    fn from(refusal: SessionOutOfReach) -> Self {
        Self {
            status: refusal.status,
            message: refusal.message.to_string(),
        }
    }
}

impl SessionOutOfReach {
    /// The same refusal, worded for a knowledge base.
    ///
    /// A mapping between the constant pairs rather than a second decision: the
    /// verdict — which of the two arms, and that it refused at all — is
    /// [`refuse_unless_reachable`]'s, and this changes only the noun. Private,
    /// because nothing outside this module should be choosing a refusal's words
    /// apart from the decision that produced it.
    fn for_knowledge_base(self) -> Self {
        let message = if self.message == SESSION_REACH_NO_KEY {
            KNOWLEDGE_BASE_REACH_NO_KEY
        } else {
            KNOWLEDGE_BASE_OUT_OF_REACH
        };
        Self { message, ..self }
    }

    /// The same refusal, worded for a schedule — [`Self::for_knowledge_base`]'s
    /// twin, and private for the same reason.
    fn for_schedule(self) -> Self {
        let message = if self.message == SESSION_REACH_NO_KEY {
            SCHEDULE_REACH_NO_KEY
        } else {
            SCHEDULE_OUT_OF_REACH
        };
        Self { message, ..self }
    }
}

impl From<SessionClassification> for TargetTier {
    /// A row the caller already holds — a listing's — is readable by
    /// construction, so it is never [`TargetTier::Unreadable`].
    fn from(classification: SessionClassification) -> Self {
        match classification {
            SessionClassification::Private => Self::Private,
            SessionClassification::Public => Self::Public,
        }
    }
}

/// May a caller in this credential state reach a session in this state?
///
/// ⚠ **Extracted so the claim is asserted rather than grepped for.** None of the
/// gated handlers can be driven from a unit test cheaply — `AppState::new()`
/// opens the ONE session DB this binary shares — so a scan for
/// `session_reach(` would keep passing against a call whose result was
/// discarded. This mapping is pure, so every corner of it is driven for real by
/// the `tests` module below (not linked: it is `#[cfg(test)]`, so rustdoc cannot
/// resolve it), and the one thing a pure function cannot see — that the gate
/// runs before the route touches anything — stays a source scan and says so.
///
/// `enforced` is DR-15's master opt-out, taken as an argument rather than read
/// here so that "the switch is off" is a corner this function can be tested at.
/// With tiers off the gate is entirely inert — including for `Unreadable`, so a
/// user who opted out still gets their 404 rather than a 403 for a chat that
/// simply is not there.
pub fn refuse_unless_reachable(
    enforced: bool,
    tier: TargetTier,
    caller: ProviderTier,
    proof: UserActionProof,
) -> Result<(), SessionOutOfReach> {
    if !enforced {
        return Ok(());
    }
    match tier {
        // A public chat is reachable by anything holding the daemon secret,
        // exactly as it was before this gate existed. A barrier that fired on
        // every chat is one people route around, and it would break every
        // client that has never sent this header.
        TargetTier::Public => Ok(()),
        // ⚠ **CAPABILITY FIRST — this is the inversion.** The rule is *caller
        // capability ≥ target classification*, which is the same rule
        // `privacy::visibility::may_read` states for the tool surface and the
        // same rule Gate A states for a bind. It was previously enforced as
        // *proof-of-human*, and the two are not the same question: a CLI running
        // Versa has the capability and can never have the proof (a terminal is
        // exactly the surface a model with shell access drives), while the
        // desktop app running Versa had the proof and was admitted. So the
        // capable caller was refused and the proven one allowed — backwards.
        //
        // The user-action arms below are KEPT, not replaced: the desktop app is
        // a legitimate caller whose reach comes from the person at the keyboard
        // rather than from the model it happens to be running, and removing
        // them would refuse every GUI read of a private chat opened on a public
        // model. Reach now has two sufficient conditions; raising a session's
        // tier and declassifying still have exactly one, and it is the proof.
        TargetTier::Private | TargetTier::Unreadable if caller.is_private() => Ok(()),
        TargetTier::Private | TargetTier::Unreadable => match proof {
            UserActionProof::Proven => Ok(()),
            UserActionProof::Unproven => Err(SessionOutOfReach {
                status: StatusCode::FORBIDDEN,
                message: SESSION_OUT_OF_REACH,
            }),
            UserActionProof::NoKeyInstalled => Err(SessionOutOfReach {
                status: StatusCode::FORBIDDEN,
                message: SESSION_REACH_NO_KEY,
            }),
        },
    }
}

/// The capability the request claims, resolved against **this install's**
/// provider registry.
///
/// The header carries a provider NAME; the tier is this daemon's own answer to
/// "what does this install think that provider is". An absent header, a name
/// this install does not publish, and a value that is not valid UTF-8 all give
/// [`ProviderTier::Public`] — the fail-safe side, and also the historical
/// behaviour for every client that has never sent it.
///
/// ⚠ **The DECLARED tier, not an instance's.** `declared_provider_tier` reads
/// `ProviderMetadata::tier`, and the two can disagree in the permissive
/// direction (`ollama` re-pointed off the machine by `OLLAMA_HOST` ships Private
/// and resolves Public). That residual is inherited rather than introduced —
/// `workflow::privacy` and the CLI's start-time refusal already reason from the
/// declared tier for the same reason: there is no instance here to ask, and
/// constructing one would need the provider's credentials just to answer a
/// routing question.
///
/// ⚠ **Deliberately NOT `pub`.** This module is one of `COMPLETE_MODULES` in the
/// wiring census (`crates/biorouter/tests/privacy_guard_wiring.rs`): every
/// public function in it must carry a census row classifying it as a reach
/// decision. This is not one — it resolves an input to [`session_reach`],
/// [`new_turn_reach`], [`work_reach`], [`schedule_reach`] and [`http_caller`], which
/// are the guards and which do carry rows — and those five, all in this file, are
/// its only callers. Making it
/// public to save an import would either break the census or add a row that
/// misdescribes what it is.
async fn caller_capability(headers: &HeaderMap) -> ProviderTier {
    let Some(name) = headers
        .get(CALLER_PROVIDER_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return ProviderTier::Public;
    };
    biorouter::workflow::privacy::declared_provider_tier(name).await
}

/// Read the named session's tier, failing closed on anything that is not a
/// readable public row.
///
/// Metadata only (`with_messages: false`): resolving the tier must not be a way
/// to load the very transcript the gate is about to refuse.
pub async fn target_tier(manager: &SessionManager, session_id: &str) -> TargetTier {
    match manager.get_session(session_id, false).await {
        Ok(session) if session.privacy_tier == SessionClassification::Private => {
            TargetTier::Private
        }
        Ok(_) => TargetTier::Public,
        Err(_) => TargetTier::Unreadable,
    }
}

pub const SESSION_INCARNATION_HEADER: &str = "x-biorouter-session-incarnation";

pub(crate) fn expected_session_incarnation(
    headers: &HeaderMap,
) -> Result<Option<i64>, SessionOutOfReach> {
    headers
        .get(SESSION_INCARNATION_HEADER)
        .map(|header| {
            header
                .to_str()
                .ok()
                .and_then(|value| value.parse::<i64>().ok())
                .filter(|token| *token != 0)
                .ok_or_else(session_changed)
        })
        .transpose()
}

pub(crate) fn session_changed() -> SessionOutOfReach {
    SessionOutOfReach {
        status: StatusCode::NOT_FOUND,
        message: "This chat could not be opened from this dictation.",
    }
}

pub(crate) async fn confirm_session_incarnation(
    manager: &SessionManager,
    id: &str,
    expected: Option<i64>,
) -> Result<(), SessionOutOfReach> {
    if let Some(expected) = expected {
        if manager.session_incarnation(id).await.ok().flatten() != Some(expected) {
            return Err(session_changed());
        }
    }
    Ok(())
}

/// The whole gate, as one call: **resolve the target session's tier first, and
/// require the user-action proof when that tier is Private.**
///
/// ⚠ **Call this before the handler does anything else.** Task 49's grant route
/// establishes the ordering and says why; this is the same rule with a session
/// as its subject. A handler that fetched the agent, or validated the request,
/// or took the turn lock first would hand an unproven caller a side channel —
/// "this chat is busy", "this extension is not enabled here", "no such session"
/// — that discloses exactly what the refusal is worded to withhold.
pub async fn session_reach(
    manager: &SessionManager,
    session_id: &str,
    headers: &HeaderMap,
) -> Result<(), SessionOutOfReach> {
    if user_action_proof(headers) != UserActionProof::Proven {
        let crew = biorouter::crew::manager().map_err(|_| SessionOutOfReach {
            status: StatusCode::FORBIDDEN,
            message: SESSION_OUT_OF_REACH,
        })?;
        if crew.is_scoped_session(session_id).await {
            return Err(SessionOutOfReach {
                status: StatusCode::FORBIDDEN,
                message: SESSION_OUT_OF_REACH,
            });
        }
    }

    // DR-15's master opt-out, read INSIDE the gate. A direct read, not a
    // `CallCapability`: an HTTP request naming a session is not a tool call and
    // has no admitted capability to inherit.
    let enforced = biorouter::privacy::privacy_tiers_enabled();
    // Short-circuit BEFORE the store read, so the opt-out costs nothing per
    // request rather than a database round trip per request.
    if enforced {
        refuse_unless_reachable(
            enforced,
            target_tier(manager, session_id).await,
            caller_capability(headers).await,
            user_action_proof(headers),
        )?;
    }
    confirm_session_incarnation(manager, session_id, expected_session_incarnation(headers)?).await
}

/// Whether a caller [`session_reach`] admitted to a chat may start a new turn in
/// it, and whether that turn may run only as a public one.
///
/// A chat's mark says what it holds, and a private model raises it by running a
/// turn there, not by being chosen. So a chat can be marked public while its next
/// turn would run on a private model. Starting that turn needs what reaching a
/// private chat needs, and a refusal answers in the same words, before anything
/// is written or queued.
///
/// `Ok(true)` is a caller that reaches public work only. The turn carries that
/// limit, because the model may change before the turn samples it
/// (`TurnExtras::public_only`). A caller attaching to a turn the daemon already
/// knows starts none, so it is not asked.
pub async fn new_turn_reach(
    state: &crate::state::AppState,
    session_id: &str,
    known_turn: bool,
    headers: &HeaderMap,
) -> Result<bool, SessionOutOfReach> {
    let proof = user_action_proof(headers);
    let enforced = biorouter::privacy::privacy_tiers_enabled();
    if known_turn || !enforced || proof == UserActionProof::Proven {
        return Ok(false);
    }
    let caller = caller_capability(headers).await;
    if caller.is_private() {
        return Ok(false);
    }
    use biorouter::privacy::next_turn::{has_no_model, next_turn_is_public};
    let live = state.peek_agent(session_id).await;
    let live = live.as_deref();
    let row = state.session_manager().get_session(session_id, false).await;
    let target = match row {
        Ok(row) if row.privacy_tier.is_private() => TargetTier::Private,
        // With no model anywhere the turn only says that no provider is set.
        Ok(row) if next_turn_is_public(&row, live).await || has_no_model(&row, live).await => {
            TargetTier::Public
        }
        Ok(_) => TargetTier::Private,
        Err(_) => TargetTier::Unreadable,
    };
    refuse_unless_reachable(enforced, target, caller, proof)?;
    Ok(true)
}

/// The gate for RUNNING WORK a caller named by its own handle — `POST
/// /active_work/{id}/cancel` — rather than by its chat's id.
///
/// `owner` is the chat that owns the work, which the route resolves from the
/// registry entry or the scheduler BEFORE anything is stopped.
///
/// * **`Some(id)` is [`session_reach`] on that chat, by the same call**, so the
///   same status, the same words, and the same answer for a chat that is gone.
///   Stopping a chat's work is never easier than reading the chat.
/// * **`None` is [`TargetTier::Unreadable`]**: work that names no chat, a
///   handle that names nothing, and a schedule that is not running. Refused
///   exactly as a private chat is, to a caller with neither the capability nor
///   the proof — for the reason [`HttpCaller::lists_work`] omits such a row,
///   and so that a refusal cannot tell a caller which of the four it hit. A
///   caller that IS admitted is let through to the route, which tells it the
///   truth (404 for a handle that names nothing).
///
/// ⚠ **Never the served-operator standing**, for the reason [`session_reach`]
/// never reads it: a stop names one chat's work, and SD-10 gives a `biorouter
/// serve` browser its operator's reach on listings and knowledge bases only. So
/// that browser can be listed a private chat's work it cannot stop — as it is
/// listed private chats it cannot open or delete.
pub async fn work_reach(
    manager: &SessionManager,
    owner: Option<&str>,
    headers: &HeaderMap,
) -> Result<(), SessionOutOfReach> {
    if let Some(session_id) = owner {
        return session_reach(manager, session_id, headers).await;
    }
    let enforced = biorouter::privacy::privacy_tiers_enabled();
    if !enforced {
        return Ok(());
    }
    refuse_unless_reachable(
        enforced,
        TargetTier::Unreadable,
        caller_capability(headers).await,
        user_action_proof(headers),
    )
}

/// The gate for a SCHEDULE a caller changes, runs or creates — every
/// `/schedule/…` write, and `POST /workflows/schedule`, which reaches the same
/// scheduler by a workflow's id.
///
/// `schedule` is the job as the scheduler holds it now, resolved by the route
/// BEFORE anything is changed; for a create it is the job about to be made, and
/// `None` is an id that names no schedule.
///
/// # What makes a schedule's work private
///
/// A schedule is not a chat, and nothing about it is stored as a tier. What it
/// has is work, and that work is private in exactly three ways, each read off
/// the job rather than asserted by the caller:
///
/// * **It acts for a private chat.** `creator_session_id` names the chat the
///   schedule was made from, and a run takes THAT chat's model
///   (`scheduler::resolve_scheduled_provider`). A private creator is a private
///   chat's standing work.
/// * **It is running in a private chat** (`current_session_id`) — the chat
///   `POST /schedule/{id}/kill` already refuses to stop for such a caller.
/// * **Its runs use a private model.** A run mints a NEW chat and binds a
///   model with no person present — the creator's, or the configured default.
///   That is the bind `POST /agent/start` refuses a proof-less caller on a
///   daemon holding a key (SD-12: *"without the refusal a model could mint a
///   private-capability chat with an extension set of its own choosing"*), and a
///   schedule's workflow file chooses its extensions. So creating, launching,
///   resuming or re-timing such work is that same bind by another door, and
///   removing or pausing it is stopping private work, which is never easier
///   than reaching it. The model is resolved by
///   `scheduler::scheduled_run_provider_name` — the run's own resolution — and
///   its tier by this install's registry, as [`caller_capability`] resolves one.
///
/// A named chat this daemon cannot read is `Unreadable`, and so is an id that
/// names no schedule, both answered as a private schedule is.
///
/// ⚠ **The three ways are ONE function, `scheduler::schedule_work`, and this
/// gate does not re-spell them.** The `/schedule` and `/loop` slash verbs answer
/// with the same function, for the chat they are typed into: until 2026-09-14
/// they asked nothing, and a caller this gate refused `POST
/// /schedule/<id>/pause` typed `/schedule pause <id>` into a public chat and
/// paused it. Two definitions of private work are the drift that reopens it.
///
/// # What stays open, deliberately
///
/// A schedule whose runs use a PUBLIC model and name no private chat is open to
/// any holder of the daemon secret, exactly as a public chat is. That is the
/// whole Schedules surface of an install configured with a public model, and a
/// barrier there would break every client that has never sent a header — the
/// CLI on a public install among them — while protecting nothing private.
///
/// ⚠ **Not a boundary against the model, and not sold as one.** The daemon
/// follows `schedule.json` (PR #251), and DR-14's filesystem deny is DEFERRED,
/// so a shell that can write that file can add, re-time or remove a row with no
/// HTTP request at all — naming any `creator_session_id` it likes. The gate
/// makes the HTTP routes say what the reach rule says; the file is #47's
/// residual, recorded in `docs/deployment/programmatic-session-access.md`.
///
/// ⚠ **Never the served-operator standing**, for the reason [`work_reach`]
/// never reads it: SD-10 gives a `biorouter serve` browser its operator's tier
/// on listings and knowledge bases only. That browser states its host's model
/// in [`CALLER_PROVIDER_HEADER`] (SD-12), which is what reaches here.
///
/// # What an admission carries forward
///
/// The decision above is about the model a run resolves NOW, and a run resolves
/// it again when it starts — the chat a schedule was made from can be deleted in
/// between, and the run then falls back to the configured default. So an
/// admission says whether the caller could reach private work at all
/// ([`ScheduleAdmission::private_reach`]), a route that arms the schedule hands
/// that to the scheduler, and a run armed by a caller that could not is refused
/// if it would bind a private model (`scheduler::scheduled_run_refusal`).
/// Measured before that existed (independent QA, 2026-09-14): with only the
/// secret, re-time a schedule made from a public chat to every minute — public
/// work, admitted — delete that public chat, and the next tick started a new
/// chat on the private default with nobody present.
///
/// ⚠ **The record is not only this gate's.** A schedule `/loop`, `/schedule` or
/// `manage_schedule` made in a public chat reaches none of these routes and
/// records no standing, and deleting that chat needs only the secret — so the
/// chain above needed no arming request at all (independent QA, 2026-09-14, on
/// the first repair). A run on NO record is refused the private default when it
/// stands in for a creator chat that is gone
/// (`scheduler::RunModelSource::DefaultInPlaceOfCreator`); nothing here decides
/// that, and nothing here needs to.
pub async fn schedule_reach(
    manager: &SessionManager,
    schedule: Option<&biorouter::scheduler::ScheduledJob>,
    headers: &HeaderMap,
) -> Result<ScheduleAdmission, SessionOutOfReach> {
    let enforced = biorouter::privacy::privacy_tiers_enabled();
    if !enforced {
        return Ok(ScheduleAdmission {
            private_reach: None,
            by_the_person: false,
        });
    }
    let capability = caller_capability(headers).await;
    let proof = user_action_proof(headers);
    // A caller admitted to a target this daemon cannot even read is admitted to
    // every target — the same observation `HttpCaller::lists_work` fast-paths
    // on — so the desktop's every click is answered without a store read or a
    // registry walk. It is also exactly the standing a run is later held to.
    let private_reach =
        refuse_unless_reachable(enforced, TargetTier::Unreadable, capability, proof).is_ok();
    let target = if private_reach {
        TargetTier::Unreadable
    } else {
        match schedule {
            None => TargetTier::Unreadable,
            // THE definition of a schedule's private work, shared with the
            // `/schedule` and `/loop` slash verbs so the two doors cannot drift.
            Some(job) => biorouter::scheduler::schedule_work(job, manager)
                .await
                .into(),
        }
    };
    refuse_unless_reachable(enforced, target, capability, proof)
        .map(|()| ScheduleAdmission {
            private_reach: Some(private_reach),
            by_the_person: proof == UserActionProof::Proven,
        })
        .map_err(SessionOutOfReach::for_schedule)
}

/// What [`schedule_reach`] let through — the standing a route records on the
/// schedule it arms, so a run that starts later is held to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleAdmission {
    /// `Some(true)`: the caller could reach private work — the user-action
    /// proof, or a stated private capability. `Some(false)`: it was admitted
    /// only because the schedule's work was public when it asked. `None`: tiers
    /// are off, so nothing was decided and nothing is recorded.
    ///
    /// Handed to the scheduler as `ScheduledJob::armed_with_private_reach`.
    pub private_reach: Option<bool>,
    /// The request carried the user-action proof, so it is the person's own. Only
    /// then does a resume or a save also decide that private work may run on a
    /// public model (`Scheduler::accept_public_model`): a stated private capability
    /// reaches the schedule, and is not the person.
    pub by_the_person: bool,
}

impl From<biorouter::scheduler::ScheduleWork> for TargetTier {
    /// A schedule's work as the target the reach decision refuses or admits —
    /// the one bit [`schedule_reach`] turns on. The reduction itself is
    /// `ScheduleWork::reduce`, asserted corner by corner where it lives.
    fn from(work: biorouter::scheduler::ScheduleWork) -> Self {
        match work {
            biorouter::scheduler::ScheduleWork::Public => Self::Public,
            biorouter::scheduler::ScheduleWork::Private => Self::Private,
            biorouter::scheduler::ScheduleWork::Unreadable => Self::Unreadable,
        }
    }
}

/// Who is asking, resolved ONCE per request and threaded through every decision
/// that request needs — the HTTP counterpart of `CallCapability`, and for the
/// same reason: a listing that re-read the master switch or re-resolved the
/// caller per row could half-believe two answers.
///
/// It carries the two facts [`session_reach`] turns on — the capability the
/// request states ([`CALLER_PROVIDER_HEADER`]) and the user-action proof — and a
/// third that only a `biorouter serve` daemon ever sets:
/// `auth::served_operator_capability`, the operator's configured tier, earned by
/// presenting the served document's cookie.
///
/// ⚠ **The third input is read by the surfaces this type serves, and never by
/// [`session_reach`].** Listings and knowledge bases were fully open to a serve
/// daemon's browser before they were gated, so honouring the operator's tier
/// there keeps that browser's reach exactly where it was. The transcript gate
/// refused that browser every private chat before this type existed, and
/// feeding the operator's tier into it would admit what it refused — the one
/// thing this change may not do. Whether a serve operator on a private provider
/// should reach a private transcript is a decision still to be made, and it is
/// recorded as open in `docs/deployment/serve-decisions.md` SD-10, not taken here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpCaller {
    /// DR-15's master opt-out, sampled with everything else.
    enforced: bool,
    /// What the request states it runs under, resolved by this daemon's
    /// registry — [`caller_capability`].
    stated: ProviderTier,
    /// A serve daemon's operator tier, for a request from its served document.
    /// `Public` on every other daemon and for every other request.
    served_operator: ProviderTier,
    proof: UserActionProof,
    /// SD-20: the person in the page a `biorouter serve` daemon served, acting through that
    /// page's own script (`auth::served_person_present`: the served document's cookie and
    /// the page script's Fetch Metadata), on a daemon whose launcher never meant to hand it
    /// a user action key. `false` on every other daemon and for every other request.
    ///
    /// ⚠ **Read only by the dictation history's decisions**, which are the person's own
    /// (DD-96, P-17), and **never by [`session_reach`]**, for the reason the served
    /// operator's tier is not: admitting the served person there would hand a browser
    /// private transcripts it has always been refused. SD-18 says the served person is
    /// admitted on no other route without a new record, and SD-20 is that record for the
    /// history alone. `the_transcript_gate_does_not_read_the_served_person` pins it.
    served_person: bool,
}

/// Resolve the caller behind one request. See [`HttpCaller`].
pub async fn http_caller(headers: &HeaderMap) -> HttpCaller {
    HttpCaller {
        enforced: biorouter::privacy::privacy_tiers_enabled(),
        stated: caller_capability(headers).await,
        served_operator: served_operator_capability(headers),
        proof: user_action_proof(headers),
        served_person: served_person_present(headers)
            && !biorouter_server::launch::expected_a_user_action_key(),
    }
}

/// The caller a settings change made from a chat is judged as, at the dictionary's and the
/// dictation history's doors (agent settings S3, Part B), so those doors answer the chat as
/// they answer a request over HTTP:
///
/// * **the chat's own request** ([`Standing::Agent`]) is a caller holding only the daemon
///   secret: no user-action header, so the proof is what such a request gets from this
///   daemon (`Unproven` on one that holds a key, `NoKeyInstalled` on one that holds none),
///   and no stated capability, so it never carries a private standing it does not have;
/// * **a change the person approved on a card** ([`Standing::PersonApproved`], minted only
///   after a proven surface's allow) carries the proof, as the person's own request from the
///   app does, and still states no private capability: a settings write never needs one.
///
/// Never the served person: SD-20 admits the page a `biorouter serve` daemon served, and a
/// chat is not that page.
///
/// [`Standing::Agent`]: biorouter::settings::standing::Standing::Agent
/// [`Standing::PersonApproved`]: biorouter::settings::standing::Standing::PersonApproved
pub(crate) fn settings_caller(standing: biorouter::settings::standing::Standing) -> HttpCaller {
    HttpCaller {
        enforced: biorouter::privacy::privacy_tiers_enabled(),
        stated: ProviderTier::Public,
        served_operator: ProviderTier::Public,
        proof: if standing.is_person() {
            UserActionProof::Proven
        } else {
            user_action_proof(&HeaderMap::new())
        },
        served_person: false,
    }
}

impl HttpCaller {
    /// Private if either capability input is: a program stating a private
    /// provider, or a serve daemon's own interface on a private one.
    fn capability(&self) -> ProviderTier {
        if self.stated.is_private() || self.served_operator.is_private() {
            ProviderTier::Private
        } else {
            ProviderTier::Public
        }
    }

    /// May this caller be shown a chat of this classification in a listing?
    ///
    /// Exactly [`refuse_unless_reachable`]'s answer for the row, so a listing is
    /// the union of what the singular gate admits one id at a time and cannot
    /// tell a caller anything per-id probing is worded to withhold. **Omission,
    /// not redaction**: a row carries an LLM-written title and a working
    /// directory, both content (§11.4), which is the rule `workspace_list`
    /// already applies to a model.
    pub fn lists_session(&self, classification: SessionClassification) -> bool {
        self.admits(TargetTier::from(classification))
    }

    /// The singular session gate for a tier read inside the caller's database snapshot.
    pub(crate) fn reaches_stored_session(&self, classification: SessionClassification) -> bool {
        refuse_unless_reachable(
            self.enforced,
            classification.into(),
            self.stated,
            self.proof,
        )
        .is_ok()
    }

    /// May this caller be shown a chat's id that a row merely NAMES — the chat a
    /// row of running work belongs to (`GET /active_work`), or the chat a
    /// schedule was created from or is running in (`GET /schedule/list`)?
    ///
    /// Two subjects, ONE decision, deliberately: a second predicate for "may
    /// this caller be told this chat exists" is exactly the drift the census
    /// exists to stop. What differs between the two callers is what they do with
    /// a `false` — `/active_work` drops the row, because the row is the chat's
    /// own command; `/schedule/list` keeps the row and drops the field, because
    /// a schedule is not a chat and an idle one names none.
    ///
    /// [`lists_session`](Self::lists_session) for a row the listing does not
    /// hold a chat for. A row of running work carries its chat's id and a title
    /// and detail holding that chat's shell command or task prompt, which is
    /// content, so it is shown exactly when the chat would be: omitted, never
    /// redacted. The chat has to be resolved to get there, and resolution can
    /// fail, so the target is [`target_tier`]'s answer — `Unreadable` for a chat
    /// this daemon cannot read.
    ///
    /// ⚠ **`owner: None` — work that names no chat — is `Unreadable` too, and
    /// so is answered exactly as a private chat's row.** Its command came from
    /// SOME chat and nothing says which; shown to a public caller, it would
    /// carry a private chat's commands out past this gate.
    /// Such a row is listed to the desktop app, to a program stating a private
    /// capability, and with tiers switched off; to nobody else. [`work_reach`]
    /// answers its cancel the same way. Registrants that know their chat say so
    /// (`ActiveWorkItem::session_id`), which keeps this arm for work that
    /// genuinely has none.
    pub async fn excluded_crew_sessions(
        &self,
    ) -> anyhow::Result<std::collections::HashSet<String>> {
        if self.proof == UserActionProof::Proven {
            return Ok(Default::default());
        }
        Ok(biorouter::crew::manager()?.scoped_session_ids().await)
    }

    pub async fn lists_work(&self, manager: &SessionManager, owner: Option<&str>) -> bool {
        if self.proof != UserActionProof::Proven {
            let Ok(crew) = biorouter::crew::manager() else {
                return false;
            };
            if let Some(id) = owner {
                if crew.is_scoped_session(id).await {
                    return false;
                }
            }
        }
        // A caller admitted to a chat this daemon cannot even read is admitted
        // to every chat — `refuse_unless_reachable` answers `Unreadable` as it
        // answers `Private`, and `Public` always — so it is answered without a
        // store read: the sidebar's one-query fast path, row by row. Pinned by
        // `the_listing_fast_path_admits_nothing_the_row_check_refuses`.
        if self.admits(TargetTier::Unreadable) {
            return true;
        }
        let target = match owner {
            Some(session_id) => target_tier(manager, session_id).await,
            None => TargetTier::Unreadable,
        };
        self.admits(target)
    }

    /// Whether private dictionary entries may shape this caller's dictation (DD-29,
    /// DD-30): the user-action proof, or a private provider stated in
    /// [`CALLER_PROVIDER_HEADER`].
    ///
    /// ⚠ **Never the served-operator standing**, for the reason [`session_reach`]
    /// never reads it: SD-10 gives a `biorouter serve` browser its operator's reach
    /// on listings and knowledge bases and nothing else, and biasing a transcript
    /// is neither (decided by the owner on 2026-11-05). A `serve` page on a private
    /// host keeps private standing anyway, because `userActionHeaders()` states the
    /// host's provider in [`CALLER_PROVIDER_HEADER`] on a browser surface (SD-12).
    ///
    /// Standing alone admits nothing: `bias_set` also needs a private capable
    /// target, which the stream route decides from the target chat, never from the
    /// caller. With tiers switched off every entry is eligible whatever this says.
    pub fn dictation_standing(&self) -> biorouter::dictation::Standing {
        biorouter::dictation::Standing::from_checked(
            self.proof == UserActionProof::Proven || self.stated.is_private(),
        )
    }

    /// Whether this caller may see a private model row whole on the Models page,
    /// and start or stop a check of a private target (SD-22): the decision a
    /// private chat's listing row gets, so a `biorouter serve` page has its
    /// operator's reach here as it does on listings (SD-10). A caller without it
    /// sees a private row reduced (`model_setup::reduce_for`) and is refused a
    /// private check with a sentence naming where to run it.
    ///
    /// ⚠ Never the served person (SD-20's dictation-only reader): SD-22 admits
    /// the served person to START a check through `provider_choice_proof`, and a
    /// private target still needs this standing on top.
    pub fn model_details_standing(&self) -> bool {
        self.admits(TargetTier::Private)
    }

    /// The one spelling of this caller's listing decision, which both
    /// listing predicates above are.
    fn admits(&self, target: TargetTier) -> bool {
        refuse_unless_reachable(self.enforced, target, self.capability(), self.proof).is_ok()
    }

    /// The reach gate for a knowledge base the caller named — the same pure
    /// decision a chat gets, with the base's tier as the target and
    /// [`KNOWLEDGE_BASE_OUT_OF_REACH`] as its words.
    ///
    /// An id that is not well-formed, and one that names no base, are
    /// [`TargetTier::Unreadable`] and so are refused exactly as a private base
    /// is — to a caller that proves nothing. A caller that does prove it is the
    /// user is let through to the handler, which tells them the truth (400 or
    /// 404). DR-15's opt-out is inert all the way down, including for the
    /// absent id, so a user who turned tiers off still gets their 404.
    pub fn reach_knowledge_base(&self, root: &Path, kb_id: &str) -> Result<(), SessionOutOfReach> {
        if !self.enforced {
            return Ok(());
        }
        refuse_unless_reachable(
            self.enforced,
            knowledge_base_tier(root, kb_id),
            self.capability(),
            self.proof,
        )
        .map_err(SessionOutOfReach::for_knowledge_base)
    }

    /// May this caller **mint** a knowledge-base id — `POST /knowledge/bases`
    /// (adversarial security review 2026-09-12, MEDIUM)?
    ///
    /// ⚠ **It takes no id, and that is the fix rather than an omission.** Create
    /// refuses an id that is taken, so an answer that depended on the id would
    /// tell its caller which ids are taken — and a private base's id is content
    /// the listing deliberately omits ([`KNOWLEDGE_BASE_OUT_OF_REACH`] says so
    /// in as many words). The old route answered a colliding private id with
    /// `400 kb '<id>' already exists at /Users/…/knowledge/<id>` and a free one
    /// with `200`, so a short dictionary of plausible names enumerated the
    /// machine's private bases, with the absolute path thrown in.
    ///
    /// The question asked instead is about the **namespace**: a not-yet-existing
    /// id has exactly the tier [`TargetTier::Unreadable`] names, and a caller
    /// that may not be told about such an id may not take one either. Because
    /// the id is never read, the refusal is the same for every id — which is the
    /// property, stated as a type rather than as a promise.
    ///
    /// What this costs, stated plainly: a caller holding nothing but the daemon
    /// secret can no longer create a knowledge base over HTTP. The desktop sends
    /// the user's proof, a program stating a private provider passes on its
    /// capability, and a `biorouter serve` operator on a private provider passes
    /// on theirs. A public serve operator is refused, and that is the same
    /// answer they already get for every private base on that machine.
    ///
    /// DR-15's opt-out is inert here as everywhere: with tiers off, creation is
    /// exactly what it was.
    pub fn mints_knowledge_base(&self) -> Result<(), SessionOutOfReach> {
        refuse_unless_reachable(
            self.enforced,
            TargetTier::Unreadable,
            self.capability(),
            self.proof,
        )
        .map_err(SessionOutOfReach::for_knowledge_base)
    }

    /// May this caller be shown a dictionary row of this tier (PR-16, DD-37)?
    ///
    /// Exactly the listing decision a chat of that classification gets
    /// ([`Self::lists_session`]): public rows to every holder of the secret, private rows
    /// to the proof, to a stated private capability, and to a `biorouter serve` page on a
    /// private host (SD-10), and every row with tiers switched off. The rule is
    /// `reach_knowledge_base`'s, not `routes::memory`'s, whose inventory lists both
    /// stores to any secret holder. **Omission, not redaction, and never a count**: a
    /// row is a term, which is content, and a count of rows withheld would say how many
    /// private terms there are.
    pub fn lists_dictionary_entry(&self, tier: EntryTier) -> bool {
        self.admits(match tier {
            EntryTier::Public => TargetTier::Public,
            EntryTier::Private => TargetTier::Private,
        })
    }

    /// Whether this caller may make a dictionary write (PR-16, DD-37, DD-38), judged from
    /// the request alone, before any row is read, so the answer cannot tell which terms
    /// exist.
    ///
    /// * **A daemon that holds a key** (the desktop's): every write, and the export,
    ///   needs the user action proof, and a caller without it is refused with
    ///   MSG-DICTIONARY-AGENT. The agent's terms go through the capability's tool.
    /// * **A daemon that holds none** (`biorouter serve`, SD-7): a write is admitted for
    ///   a row the caller can list (`row`, when the write names one), as a `serve`
    ///   browser may make (O-4). A tier change is refused with MSG-DICTIONARY-HOST-TIER,
    ///   a raise of the settings with MSG-DICTIONARY-HOST-SETTINGS, and a private add or
    ///   import from a caller without private standing with MSG-DICTIONARY-HOST-PRIVATE,
    ///   one constant sentence (oracle rule 1). Private standing is
    ///   [`Self::dictation_standing`]'s: the proof or a stated private capability, never
    ///   the served operator's tier, which lists rows and never stamps a write.
    ///
    /// The managed policy is the route's to add: it refuses the same way on both.
    pub fn authorizes_dictionary_write(
        &self,
        write: &DictionaryWrite,
        row: Option<EntryTier>,
    ) -> Result<(), DictionaryRefusal> {
        match self.proof {
            UserActionProof::Proven => Ok(()),
            UserActionProof::Unproven => Err(DictionaryRefusal::agent()),
            UserActionProof::NoKeyInstalled => match write {
                DictionaryWrite::TierChange { to } => Err(DictionaryRefusal::host_tier(*to)),
                DictionaryWrite::Settings {
                    raising: Some(option),
                } => Err(DictionaryRefusal::host_settings(option)),
                DictionaryWrite::Settings { raising: None } | DictionaryWrite::Export => Ok(()),
                DictionaryWrite::Entries { private: true }
                    if !self.dictation_standing().is_private() =>
                {
                    Err(DictionaryRefusal::host_private())
                }
                DictionaryWrite::Entries { .. } => match row {
                    Some(tier) if !self.lists_dictionary_entry(tier) => {
                        Err(super::dictionary::not_found())
                    }
                    _ => Ok(()),
                },
            },
        }
    }

    /// The tier a write admitted by [`Self::authorizes_dictionary_write`] is stamped with
    /// ("Who stamps the tier"): never a tier a client sends that the daemon trusts.
    ///
    /// * **A daemon that holds a key**, for the person, whose proof admitted the write:
    ///   `chosen` for an add or an import (**Only in private chats**), and an edit keeps
    ///   the row's own tier (`existing`).
    /// * **A daemon that holds none**: the caller's standing, for an add and an edit
    ///   alike. An edit's stamp is `max(existing, standing)`, so a caller with private
    ///   standing who edits a public row writes into its private twin and the public row
    ///   stays as it was (DD-35). A caller without private standing never creates a
    ///   private row or moves a public row into the private tier; it may change private
    ///   rows it can list, which only the served operator's tier on a private host allows
    ///   (SD-10, the residual P-7 records). A chosen private tier above the standing never
    ///   reaches here, because the write was refused.
    pub fn dictionary_write_stamp(
        &self,
        chosen: EntryTier,
        existing: Option<EntryTier>,
    ) -> EntryTier {
        match self.proof {
            UserActionProof::NoKeyInstalled => {
                let standing = if self.dictation_standing().is_private() {
                    EntryTier::Private
                } else {
                    EntryTier::Public
                };
                existing.map_or(standing, |tier| tier.max(standing))
            }
            UserActionProof::Proven | UserActionProof::Unproven => existing.unwrap_or(chosen),
        }
    }

    /// Whether this request is the person whose dictation history it is (DD-96, P-17): the
    /// user action proof on a daemon that holds a key, and on one that holds none the
    /// person in the served page (SD-20). Never a stated capability or the served
    /// operator's tier, which are a model's and a host's, not a person's.
    fn is_the_person(&self) -> bool {
        match self.proof {
            UserActionProof::Proven => true,
            UserActionProof::NoKeyInstalled => self.served_person,
            UserActionProof::Unproven => false,
        }
    }

    /// May this caller be shown a dictation history entry of this tier (DD-96, P-17)?
    ///
    /// Public entries to every holder of the secret; private entries to the person alone
    /// ([`Self::is_the_person`]), and to every caller with tiers switched off (DR-15).
    /// **Stricter than [`Self::lists_dictionary_entry`] on purpose**: a program that states
    /// a private provider in [`CALLER_PROVIDER_HEADER`] is a model, and the history is a
    /// record of the person's speech from every surface, not one chat's data, so no model
    /// lists it over HTTP ("user warns, agent never"). A model reads the history only
    /// through `dictionary__search_dictations`, in the person's own chat, under Gate D.
    /// **Omission, not redaction, and never a count.**
    pub fn lists_dictation_history_entry(&self, tier: EntryTier) -> bool {
        !self.enforced || !tier.is_private() || self.is_the_person()
    }

    /// Whether a dictation stream this request creates is kept in the history (DD-96,
    /// 6.1 of the history design): a stream the person started, which is the proof on a
    /// daemon that holds a key and the person in the served page on one that holds none
    /// (SD-20). A holder of the secret who uploads audio gets its transcript and leaves no
    /// entry. Whether the person keeps a history at all (`keep_history`) and the managed
    /// `history` key are read when the entry would be written, not here.
    pub fn records_dictation_history(&self) -> bool {
        self.is_the_person()
    }

    /// Whether this caller may make a dictation history write (DD-96, SD-20), judged from
    /// the request alone, before any entry is read, so the answer cannot tell which entries
    /// exist.
    ///
    /// * **A daemon that holds a key**: every write needs the user action proof, and a
    ///   caller without it is refused with MSG-HISTORY-AGENT.
    /// * **A daemon that holds none** (`biorouter serve`): a delete or a clear is admitted
    ///   for an entry the caller can list (`entry`, when the write names one); a tier
    ///   change and a raised setting are the served person's (SD-20) and otherwise refused
    ///   with MSG-HISTORY-HOST-TIER and MSG-HISTORY-HOST-SETTINGS; a lowered setting is
    ///   admitted.
    ///
    /// The managed `history` key is the route's to add: it refuses tier changes and
    /// raises the same way on both.
    pub fn authorizes_dictation_history_write(
        &self,
        write: &HistoryWrite,
        entry: Option<EntryTier>,
    ) -> Result<(), HistoryRefusal> {
        match self.proof {
            UserActionProof::Proven => Ok(()),
            UserActionProof::Unproven => Err(HistoryRefusal::agent()),
            UserActionProof::NoKeyInstalled => match write {
                HistoryWrite::TierChange { to } if !self.served_person => {
                    Err(HistoryRefusal::host_tier(*to))
                }
                HistoryWrite::Settings {
                    raising: Some(option),
                } if !self.served_person => Err(HistoryRefusal::host_settings(option)),
                HistoryWrite::TierChange { .. } | HistoryWrite::Settings { .. } => Ok(()),
                HistoryWrite::Entries => match entry {
                    Some(tier) if !self.lists_dictation_history_entry(tier) => {
                        Err(super::dictation_history::not_found())
                    }
                    _ => Ok(()),
                },
            },
        }
    }
}

/// A dictionary write, as [`HttpCaller::authorizes_dictionary_write`] judges it. Each
/// variant carries only what the request itself states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictionaryWrite {
    /// An add, an edit, a delete, a keep, an accept, a dismiss, an import or an
    /// observation. `private` is a requested private tier: an add's or an import's
    /// `private: true`, or an imported row marked `"tier": "private"`.
    Entries { private: bool },
    /// `POST /dictionary/entries/{id}/tier`.
    TierChange { to: EntryTier },
    /// `POST /dictionary/settings`. `raising` is the option a raise asks for, as the
    /// terminal spells it (`--agent-writes add`, `--learn-from-chats on`), or `None` when
    /// the request only lowers.
    Settings { raising: Option<String> },
    /// `GET /dictionary/export`: a read, but one whose file leaves Biorouter, so a keyed
    /// daemon asks for the person.
    Export,
}

/// A refused dictionary request: its status, its code and its one sentence, which names
/// no term (oracle rule 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryRefusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl DictionaryRefusal {
    fn agent() -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "agent",
            message: super::dictionary::MSG_DICTIONARY_AGENT.to_string(),
        }
    }

    fn host_tier(to: EntryTier) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "host_tier",
            message: super::dictionary::msg_dictionary_host_tier(to),
        }
    }

    fn host_settings(option: &str) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "host_settings",
            message: super::dictionary::msg_dictionary_host_settings(option),
        }
    }

    fn host_private() -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "host_private",
            message: super::dictionary::MSG_DICTIONARY_HOST_PRIVATE.to_string(),
        }
    }
}

impl IntoResponse for DictionaryRefusal {
    fn into_response(self) -> Response {
        (
            self.status,
            axum::Json(serde_json::json!({ "code": self.code, "message": self.message })),
        )
            .into_response()
    }
}

/// A dictation history write, as [`HttpCaller::authorizes_dictation_history_write`] judges
/// it. Each variant carries only what the request itself states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryWrite {
    /// A delete of one entry or of several, or a clear.
    Entries,
    /// `POST /dictation/history/{id}/tier`.
    TierChange { to: EntryTier },
    /// `POST /dictation/history/settings`. `raising` is the option a raise asks for, as the
    /// terminal spells it (`--keep on`, `--public-by-default on`), or `None` when the
    /// request only lowers.
    Settings { raising: Option<String> },
}

/// A refused dictation history request: its status, its code and its one sentence, which
/// names no text and no id (7.5 of the history design, rule 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRefusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl HistoryRefusal {
    fn agent() -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "agent",
            message: super::dictation_history::MSG_HISTORY_AGENT.to_string(),
        }
    }

    fn host_tier(to: EntryTier) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "host_tier",
            message: super::dictation_history::msg_history_host_tier(to),
        }
    }

    fn host_settings(option: &str) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "host_settings",
            message: super::dictation_history::msg_history_host_settings(option),
        }
    }
}

impl IntoResponse for HistoryRefusal {
    fn into_response(self) -> Response {
        (
            self.status,
            axum::Json(super::dictation_history::DictationHistoryErrorBody {
                code: self.code.to_string(),
                message: self.message,
            }),
        )
            .into_response()
    }
}

/// A named knowledge base, reduced to the bit the gate turns on.
///
/// ⚠ **Absent is not public here**, though it is in
/// [`biorouter_mcp::knowledge::tier::is_private`], and both are right for their
/// callers. The tier store reads an absent base as public because "nothing is
/// there to leak" and refusing would stop a public chat creating one. At this
/// gate the question is what a REFUSAL says, and a caller told "private" for one
/// id and "not found" for another has been handed an oracle; so an absent (or
/// malformed) id is answered as a private one. Creating a base is `POST
/// /knowledge/bases`, which names no existing id and is not behind this gate.
fn knowledge_base_tier(root: &Path, kb_id: &str) -> TargetTier {
    use biorouter_mcp::knowledge::{paths, tier};
    if paths::validate_kb_id(kb_id).is_err() || !paths::kb_root(root, kb_id).is_dir() {
        return TargetTier::Unreadable;
    }
    if tier::is_private(root, kb_id) {
        TargetTier::Private
    } else {
        TargetTier::Public
    }
}

/// `GET|POST /knowledge/active` — the gated route whose router does not have an
/// [`AppState`](crate::state::AppState) to resolve a tier with.
///
/// ⚠ **A middleware rather than a line in the handler, and that is a plumbing
/// constraint rather than a design preference.** `knowledge::router` is
/// deliberately state-typed on `Arc<KnowledgeService>` so it can be tested
/// without constructing an `AppState` (and `crates/biorouter-server/tests/
/// knowledge_routes.rs` does exactly that — 46 tests on this branch, measured,
/// not carried over). Widening that state would touch every one of its ~35
/// handlers and every one of those tests, to gate a single route. So the gate is
/// layered onto the nested router instead, where it is the first thing the
/// request meets.
///
/// It buffers the body ONLY for the route it gates. Everything else under
/// `/knowledge` — including 25 MB multipart ingests — passes through untouched.
pub async fn gate_knowledge_active(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<crate::state::AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    // `nest` strips the prefix before the inner router sees the request, and a
    // layer added to that inner router runs inside it — so the path here is
    // `/active`. The prefixed spelling is accepted too, so that moving this
    // layer to the outer router (or a change in how `nest` rewrites the URI)
    // cannot silently turn a security gate into a no-op. Which spelling arrives
    // is pinned by `the_knowledge_active_gate_is_actually_wired`.
    let path = request.uri().path();
    let active_path = path == "/active" || path == "/knowledge/active";
    if !active_path {
        return next.run(request).await;
    }

    if request.method() == axum::http::Method::GET {
        let session_id = request.uri().query().and_then(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == "session_id")
                .map(|(_, value)| value.into_owned())
        });
        if let Some(session_id) = session_id {
            if let Err(refusal) =
                session_reach(state.session_manager(), &session_id, request.headers()).await
            {
                return refusal.into_response();
            }
        }
        return next.run(request).await;
    }
    if request.method() != axum::http::Method::POST {
        return next.run(request).await;
    }

    let (parts, body) = request.into_parts();
    // A selection edit is a handful of ids. The cap is not a policy, it is a
    // refusal to buffer something unbounded in a middleware.
    let Ok(bytes) = axum::body::to_bytes(body, 1024 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "request body too large").into_response();
    };
    // A body this does not understand is passed on unchanged: the handler owns
    // the 400, and answering it here would make the gate a second, divergent
    // parser of the same request.
    if let Some(session_id) = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|body| {
            body.get("session_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
    {
        if let Err(refusal) =
            session_reach(state.session_manager(), &session_id, &parts.headers).await
        {
            return refusal.into_response();
        }
    }

    next.run(axum::extract::Request::from_parts(
        parts,
        axum::body::Body::from(bytes),
    ))
    .await
}

/// Every `/knowledge/bases/{id}…` route, behind ONE layer (issue #56, QA
/// 2026-09-10 H2).
///
/// The tool path refused a public caller a private base at
/// `KnowledgeServer::call_tool`; these routes called the service directly and
/// handed the same base's pages, graph, history, location and a `.brkb` of the
/// whole tree to a caller holding nothing but the daemon secret. The plan had
/// left them ungated on the premise that "the Knowledge view is the user, not a
/// model" — true of the renderer, and false of the secret, which a public chat's
/// own shell recovered with `ps eww` (AR-11). The user is now told apart the
/// way every other private surface tells them apart: by the proof the desktop
/// sends, or by the private capability a program states.
///
/// ⚠ **A layer on a sub-router of exactly the routes that name a base, not a
/// list of routes.** `knowledge::base_routes` puts every `{id}` route in one
/// router and `knowledge::router` `route_layer`s this onto it, so the gate reads
/// the `id` the router itself matched — percent-decoded exactly as each handler's
/// `Path` sees it. Reads and writes alike: a caller that may not read a base may
/// not rewrite, restore, merge or delete it either, which is F0's lesson applied
/// here before anyone measured it.
///
/// ⚠ **"and any route added later is gated by construction" was a claim axum does
/// not support, and this doc made it until 2026-09-12.** `Router::route_layer`
/// wraps the routes present when it is *called* and returns a new map; a route
/// registered afterwards is not wrapped, and nothing says so. `base_routes` is
/// therefore now ungated by construction and the layer is applied to its return
/// value at its single call site, which is the shape that makes appending a
/// route safe — see that function, and
/// `every_route_that_names_a_base_is_inside_the_gated_sub_router`, which reads
/// the file rather than trusting either doc.
///
/// It runs before the handler's own extractors, so a refused request never has
/// its body parsed, its model constructed or its base looked up.
pub async fn gate_knowledge_base(
    axum::extract::State(svc): axum::extract::State<Arc<KnowledgeService>>,
    params: axum::extract::RawPathParams,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let kb_id = params
        .iter()
        .find(|(key, _)| *key == "id")
        .map(|(_, value)| value.to_owned());
    // Unreachable through `knowledge::router`, where every route this layer
    // wraps captures `{id}`. Refused rather than waved through, so that a route
    // moved in here without the capture fails closed instead of open.
    let Some(kb_id) = kb_id else {
        return (StatusCode::FORBIDDEN, KNOWLEDGE_BASE_OUT_OF_REACH).into_response();
    };
    let caller = http_caller(request.headers()).await;
    if let Err(refusal) = caller.reach_knowledge_base(svc.root(), &kb_id) {
        return refusal.into_response();
    }
    next.run(request).await
}

/// Every `/dictionary/entries/{id}…` route, behind ONE layer (PR-16, DD-37, oracle
/// rule 2): parse the id, read the store's view, and answer 404 with MSG-NOT-FOUND for an
/// id that names no row, names an `auto` row seen once (never listed by any route), or
/// names a row this caller may not list, before the handler runs. The three are one
/// answer, byte for byte, so a probe cannot tell a private term's id from a made up one.
///
/// ⚠ **The tier route is decided before the id is read.** A tier change needs the proof
/// on a daemon that holds a key and is refused on one that holds none
/// (MSG-DICTIONARY-HOST-TIER), and both answers come from the request alone, here, ahead
/// of the lookup, so they too are the same for every id. The body is read for its `tier`
/// only, to name the verb the terminal command takes, and handed on unchanged.
///
/// A route layer on the router of exactly the routes that name an entry, applied at its
/// single call site in `routes::dictionary`, the shape `gate_knowledge_base` takes and for
/// its reason: `route_layer` wraps the routes present when it is called.
pub async fn gate_dictionary_entry(
    params: axum::extract::RawPathParams,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let id = params
        .iter()
        .find(|(key, _)| *key == "id")
        .map(|(_, value)| value.to_owned());
    let caller = http_caller(request.headers()).await;
    let request = if request.uri().path().ends_with("/tier") {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, super::dictionary::MAX_JSON_BYTES).await else {
            // The shape of every other dictionary refusal, `too_large`'s.
            return DictionaryRefusal {
                status: StatusCode::PAYLOAD_TOO_LARGE,
                code: "too_large",
                message: String::new(),
            }
            .into_response();
        };
        let to = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(
                |body| match body.get("tier").and_then(serde_json::Value::as_str) {
                    Some("public") => Some(EntryTier::Public),
                    Some("private") => Some(EntryTier::Private),
                    _ => None,
                },
            );
        if let Err(refusal) = caller.authorizes_dictionary_write(
            &DictionaryWrite::TierChange {
                to: to.unwrap_or(EntryTier::Public),
            },
            None,
        ) {
            // A body with no readable tier names no verb: the sentence keeps `<verb>`.
            let refusal = match (to, refusal.code) {
                (None, "host_tier") => DictionaryRefusal {
                    message: super::dictionary::MSG_DICTIONARY_HOST_TIER.to_string(),
                    ..refusal
                },
                _ => refusal,
            };
            return refusal.into_response();
        }
        axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes))
    } else {
        request
    };
    // Unreachable through `routes::dictionary`, where every route this layer wraps
    // captures `{id}`; refused as a missing row so a route moved here without the
    // capture fails closed.
    let Some(id) = id
        .as_deref()
        .and_then(dictionary_store::store::EntryId::parse)
    else {
        return super::dictionary::not_found().into_response();
    };
    // The routes' one cached handle: an unchanged store costs two `stat` calls here, not a
    // parse, and the gate and the handler read the same copy.
    let view = match tokio::task::spawn_blocking(|| super::dictionary::shared_store().view()).await
    {
        Ok(Ok(view)) => view,
        Ok(Err(dictionary_store::store::StoreError::Unreadable { path })) => {
            return super::dictionary::unreadable(&path).into_response();
        }
        _ => return super::dictionary::write_failed().into_response(),
    };
    let listed = view.find(&id).is_some_and(|entry| {
        caller.lists_dictionary_entry(entry.tier) && super::dictionary::ever_listed(entry)
    });
    if !listed {
        return super::dictionary::not_found().into_response();
    }
    next.run(request).await
}

/// The dictation history's counterpart of [`gate_dictionary_entry`] (DD-96; 7.5 of the
/// history design, rules 1 and 7): 404 with MSG-HISTORY-NOT-FOUND for an id that is not
/// well formed, one that names no entry and one that names an entry this caller may not
/// list, before the handler runs. The three are one answer, byte for byte, so a probe
/// cannot tell a private dictation's id from a made up one.
///
/// ⚠ **The tier route is decided before the id is read**, as the dictionary's is: the
/// proof on a daemon that holds a key, the served person on one that holds none (SD-20,
/// MSG-HISTORY-HOST-TIER otherwise), and the managed `history` key, all from the request
/// alone, so they too are the same for every id. The body is read for its `tier` only, to
/// name the verb the terminal command takes, and handed on unchanged.
///
/// A route layer on the router of exactly the routes that name an entry, applied at its
/// single call site in `routes::dictation_history`.
pub async fn gate_dictation_history_entry(
    params: axum::extract::RawPathParams,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use super::dictation_history as history;
    let id = params
        .iter()
        .find(|(key, _)| *key == "id")
        .map(|(_, value)| value.to_owned());
    let caller = http_caller(request.headers()).await;
    let request = if request.uri().path().ends_with("/tier") {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, history::MAX_JSON_BYTES).await else {
            return history::too_large().into_response();
        };
        let to = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(
                |body| match body.get("tier").and_then(serde_json::Value::as_str) {
                    Some("public") => Some(EntryTier::Public),
                    Some("private") => Some(EntryTier::Private),
                    _ => None,
                },
            );
        if let Err(refusal) = caller.authorizes_dictation_history_write(
            &HistoryWrite::TierChange {
                to: to.unwrap_or(EntryTier::Public),
            },
            None,
        ) {
            // A body with no readable tier names no verb: the sentence keeps `<verb>`.
            let refusal = match (to, refusal.code) {
                (None, "host_tier") => HistoryRefusal {
                    message: history::MSG_HISTORY_HOST_TIER.to_string(),
                    ..refusal
                },
                _ => refusal,
            };
            return refusal.into_response();
        }
        if let Some(refusal) = history::policy_refusal() {
            return refusal.into_response();
        }
        axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes))
    } else {
        request
    };
    // Unreachable through `routes::dictation_history`, where every route this layer wraps
    // captures `{id}`; refused as a missing entry so a route moved here without the
    // capture fails closed.
    let Some(id) = id.filter(|id| history::is_entry_id(id)) else {
        return history::not_found().into_response();
    };
    let store = history::shared_history();
    let found = match tokio::task::spawn_blocking(move || store.get(&id)).await {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => return history::store_refusal(error).into_response(),
        Err(_) => return history::write_failed().into_response(),
    };
    if !found.is_some_and(|entry| caller.lists_dictation_history_entry(entry.tier)) {
        return history::not_found().into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::body_of;

    const PROOFS: [UserActionProof; 3] = [
        UserActionProof::Proven,
        UserActionProof::Unproven,
        UserActionProof::NoKeyInstalled,
    ];

    const CAPABILITIES: [ProviderTier; 2] = [ProviderTier::Public, ProviderTier::Private];

    /// **The inversion, stated as an assertion.** A caller running a model
    /// hosted inside the institution reaches a private chat *because of that*,
    /// with no proof of a human anywhere — including on a daemon that was never
    /// handed a user-action key at all.
    ///
    /// This is the case the gate used to get exactly backwards: `biorouter
    /// session send <id>` running Versa was refused, while the desktop app
    /// running Versa was allowed, on a rule that measured the surface rather
    /// than the capability.
    #[test]
    fn a_private_capability_reaches_a_private_chat_without_any_human_proof() {
        for proof in PROOFS {
            assert!(
                refuse_unless_reachable(true, TargetTier::Private, ProviderTier::Private, proof)
                    .is_ok(),
                "a caller whose capability already covers this chat was refused ({proof:?})"
            );
        }
    }

    /// The whole rule, at every corner, in the direction that matters: a private
    /// target is out of reach of a caller that has NEITHER the capability nor
    /// the user's proof.
    #[test]
    fn a_public_caller_without_the_users_proof_cannot_reach_a_private_chat() {
        assert!(refuse_unless_reachable(
            true,
            TargetTier::Private,
            ProviderTier::Public,
            UserActionProof::Proven
        )
        .is_ok());
        for proof in [UserActionProof::Unproven, UserActionProof::NoKeyInstalled] {
            assert!(
                refuse_unless_reachable(true, TargetTier::Private, ProviderTier::Public, proof)
                    .is_err(),
                "a caller holding nothing but the daemon secret reached a private chat ({proof:?})"
            );
        }
    }

    /// …and a public target is completely unaffected, for every caller.
    ///
    /// This is the half a gate written only for the refusal loses. A barrier
    /// that fired on every chat would break every client that has never sent
    /// either header — which is all of them, for every public chat — and DR-16's
    /// posture is a CONDITION, not a wall in front of the user.
    #[test]
    fn a_public_target_is_reachable_by_every_caller() {
        for capability in CAPABILITIES {
            for proof in PROOFS {
                assert!(
                    refuse_unless_reachable(true, TargetTier::Public, capability, proof).is_ok(),
                    "the gate is a wall in front of the user, not a condition \
                     ({capability:?}, {proof:?})"
                );
            }
        }
    }

    /// Issue #56 Task 58, Step 4.3. A caller cannot distinguish "no such
    /// session" from "private session" **from the response**.
    ///
    /// Byte-for-byte on both the status and the message, because either half
    /// alone is an oracle: a 403 and a 404 enumerate the machine's private chats
    /// just as well as two different sentences do.
    ///
    /// ⚠ It holds for the ADMITTED corners too, and that is not vacuous: a
    /// private-capability caller is admitted for both, so it learns which it was
    /// from what the handler does next — which is fine, because a caller whose
    /// capability already covers private chats is not an enumerator of them.
    /// What must never differ is the REFUSAL, and this asserts every pair.
    #[test]
    fn no_such_session_and_a_private_session_are_the_same_refusal() {
        for capability in CAPABILITIES {
            for proof in PROOFS {
                assert_eq!(
                    refuse_unless_reachable(true, TargetTier::Unreadable, capability, proof),
                    refuse_unless_reachable(true, TargetTier::Private, capability, proof),
                    "the refusal tells a caller whether the chat exists \
                     ({capability:?}, {proof:?})"
                );
            }
        }
    }

    /// Open question 23. A daemon that was handed no user-action key refuses
    /// rather than allows — including the person at the keyboard — and says so
    /// in different words, because reporting "this daemon cannot verify a human"
    /// as "you are not a human" sends them hunting for a permission they can
    /// never obtain.
    ///
    /// ⚠ Still true, and still *reachable*: the inversion gives a keyless daemon
    /// a way through (bring the capability), but a public-capability caller on
    /// one is refused exactly as before. That is the point of open question 23's
    /// separate sentence — a headless `biorouterd agent` has no keyboard to
    /// prove anything from, so telling it to be a human is a dead end.
    #[test]
    fn a_keyless_daemon_refuses_rather_than_allows_and_says_which() {
        let keyless = refuse_unless_reachable(
            true,
            TargetTier::Private,
            ProviderTier::Public,
            UserActionProof::NoKeyInstalled,
        )
        .expect_err("a keyless daemon must refuse");
        let unproven = refuse_unless_reachable(
            true,
            TargetTier::Private,
            ProviderTier::Public,
            UserActionProof::Unproven,
        )
        .expect_err("an unproven caller must be refused");
        assert_eq!(keyless.message, SESSION_REACH_NO_KEY);
        assert_eq!(unproven.message, SESSION_OUT_OF_REACH);
        assert_ne!(
            keyless.message, unproven.message,
            "a daemon with no user-action key must not be told it is the model"
        );
        // …and neither of them is a way to learn the tier: both say the same
        // thing whether the chat is private or absent, which is the assertion
        // above, and both are 403.
        assert_eq!(keyless.status, StatusCode::FORBIDDEN);
        assert_eq!(unproven.status, StatusCode::FORBIDDEN);
    }

    /// DR-15's master opt-out turns the whole gate off — including for an
    /// `Unreadable` target, so a user who opted out still gets their 404 for a
    /// chat that simply is not there rather than a 403 for one that is.
    #[test]
    fn the_master_switch_turns_the_whole_gate_off() {
        for tier in [
            TargetTier::Public,
            TargetTier::Private,
            TargetTier::Unreadable,
        ] {
            for capability in CAPABILITIES {
                for proof in PROOFS {
                    assert!(
                        refuse_unless_reachable(false, tier, capability, proof).is_ok(),
                        "the master opt-out did not reach this gate \
                         ({tier:?}, {capability:?}, {proof:?})"
                    );
                }
            }
        }
    }

    /// The header carries a NAME and this daemon resolves the tier itself, so a
    /// caller cannot mint a capability by asserting one.
    ///
    /// Driven against the real registry (`declared_provider_tier`), not a
    /// fixture: the value that matters is what *this install* publishes, and a
    /// stubbed table would keep passing after a provider's tier changed.
    #[tokio::test]
    async fn the_capability_header_is_resolved_against_the_real_registry() {
        let of = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                CALLER_PROVIDER_HEADER,
                axum::http::HeaderValue::from_str(value).unwrap(),
            );
            headers
        };

        assert_eq!(
            caller_capability(&of("versa_azure")).await,
            ProviderTier::Private,
            "an institutional provider must resolve Private, or the CLI can never reach its \
             own private chats"
        );
        // A public model, an unknown name, an empty value and no header at all
        // are all Public — the fail-safe side, and the historical behaviour for
        // every client that has never sent this.
        assert_eq!(
            caller_capability(&of("anthropic")).await,
            ProviderTier::Public
        );
        assert_eq!(
            caller_capability(&of("private")).await,
            ProviderTier::Public,
            "a caller that spells a TIER rather than a provider must not be believed"
        );
        assert_eq!(
            caller_capability(&of("no-such-provider-xyz")).await,
            ProviderTier::Public
        );
        assert_eq!(caller_capability(&of("   ")).await, ProviderTier::Public);
        assert_eq!(
            caller_capability(&HeaderMap::new()).await,
            ProviderTier::Public
        );
    }

    /// **The wiring half.** A capability the caller never sends is a capability
    /// nobody has: the gate would be correct and every CLI command would still
    /// be refused, which is this campaign's signature failure.
    ///
    /// A cross-crate source scan because the CLI carries no HTTP client and
    /// cannot be driven against this router from here — its daemon requests are
    /// hand-built strings. What is asserted is that the one place those strings
    /// are built names this exact header, so a rename on either side turns the
    /// build red rather than silently un-wiring the gate.
    #[test]
    fn the_cli_sends_the_capability_header_this_gate_reads() {
        let cli = include_str!("../../../biorouter-cli/src/commands/session_watch.rs");

        // (1) The CLI spells this exact header, as a declaration rather than
        //     anywhere in its prose — a mention in a comment is not wiring, and
        //     this campaign has already shipped a grep gate that passed on one.
        assert!(
            cli.contains(&format!(
                "const CALLER_PROVIDER_HEADER: &str = \"{CALLER_PROVIDER_HEADER}\""
            )),
            "the CLI no longer declares `{CALLER_PROVIDER_HEADER}`, so every session-addressing \
             command it runs is a public-capability caller and the inversion buys nothing"
        );

        // (2) …and it is emitted from the one place that composes a request's
        //     headers, which BOTH request builders call. `watch` is a GET and
        //     `send` / `attach` are POSTs; a header put on one builder only
        //     leaves the other half of the surface refused, which is exactly the
        //     "guarded at three doors of four" failure.
        assert!(
            cli.contains("out.push_str(CALLER_PROVIDER_HEADER);"),
            "nothing in the CLI writes `{CALLER_PROVIDER_HEADER}` onto a request"
        );
        for builder in [
            "pub(crate) fn build_get_request",
            "pub(crate) fn build_post_request",
        ] {
            let body = body_of(cli, builder);
            assert!(
                body.contains("auth.headers()"),
                "{builder} composes its headers itself instead of through the one place that \
                 emits `{CALLER_PROVIDER_HEADER}`"
            );
        }
    }

    /// §14.4's content rule, and the marker rule beside it.
    ///
    /// The refusal must name the boundary and nothing about the chat, and it
    /// must not claim to be one of the other two user-proof refusals: their
    /// toasts say *switch this chat's model* and *branch it from the chat
    /// window*, and both would send the user somewhere that cannot help.
    #[test]
    fn the_refusal_names_the_boundary_and_nothing_about_the_chat() {
        for message in [SESSION_OUT_OF_REACH, SESSION_REACH_NO_KEY] {
            assert!(
                !message.contains(biorouter::privacy::refusal::USER_ACTION_REFUSAL_MARKER),
                "this refusal is claiming to be the model picker's: {message}"
            );
            assert!(
                !message.contains(crate::routes::session::COPY_OF_PRIVATE_REFUSAL_MARKER),
                "this refusal is claiming to be the branch refusal's: {message}"
            );
        }
        // The retry is foreclosed in the arm a model actually reaches. The
        // keyless arm is the human's, and tells them where to go instead.
        assert!(SESSION_OUT_OF_REACH.contains("Do not retry"));
    }

    /// **A signpost for the operator, never a recipe for the caller.**
    ///
    /// This replaced a version of the constant that named
    /// [`CALLER_PROVIDER_HEADER`], gave an example value that resolves Private
    /// on a real install, and told the reader to send it.
    ///
    /// ⚠ The defect that version was written against is real, and its half of
    /// this test keeps its force: an agent read the refusal in full, took
    /// "reachable from a session running a private model" for a state it had no
    /// way to enter, and reported the absence of a channel that has always
    /// shipped. `contains("private model")` would have passed throughout. But
    /// the cure went past the wall it was decorating. The reader of this 403 is
    /// a MODEL far more often than a person, and a refused caller told which
    /// header to add reads itself straight out of "do not retry as you are";
    /// `routes/status.rs` states the rule for the arm beside this one in as
    /// many words, that a refusal handing the reader a working command is the
    /// opposite move on the adjacent arm.
    ///
    /// So both halves are asserted together and neither is optional: the
    /// refusal names the page that documents the channel (discoverable, so no
    /// reader concludes there is none), and it carries no header name and no
    /// example value (not actionable, so no reader takes it for the retry). The
    /// mechanism is asserted to be ON that page, which is what stops a future
    /// "help the caller" edit from moving it back here and still passing.
    #[test]
    fn the_refusal_signposts_the_operator_page_without_handing_over_a_recipe() {
        // Read at compile time, so renaming or moving the page breaks this
        // build rather than leaving the refusal pointing at nothing.
        let doc = include_str!("../../../../docs/deployment/programmatic-session-access.md");
        let title = doc
            .lines()
            .next()
            .and_then(|first| first.strip_prefix("# "))
            .expect("the signposted page must open with an H1 title");

        assert!(
            SESSION_OUT_OF_REACH.contains(title),
            "the refusal leaves a program believing there is no programmatic channel at all, \
             which is the report that prompted this sentence: it must name `{title}`"
        );
        assert!(
            doc.contains(CALLER_PROVIDER_HEADER),
            "the page the refusal signposts no longer carries `{CALLER_PROVIDER_HEADER}`, so \
             the signpost points at nothing an operator can act on"
        );

        // …and the refusal hands the refused caller nothing to retry with.
        assert!(
            !SESSION_OUT_OF_REACH.contains(CALLER_PROVIDER_HEADER),
            "the refusal names the header, which to a refused model reads as the retry it was \
             just told not to attempt"
        );
        assert!(
            !SESSION_OUT_OF_REACH.contains("versa_azure"),
            "the refusal carries a provider value that resolves Private on a real install, and \
             with the header name that is a working recipe rather than a refusal"
        );

        // The stop clause keeps its unqualified force, and the signpost sits
        // BEFORE it, so the last thing a model reads is the stop.
        assert!(
            SESSION_OUT_OF_REACH.contains(
                "Do not retry as you are; the same call will be refused again, and no setting, \
                 hook or permission mode changes it."
            ),
            "the unqualified stop clause is gone, and foreclosing the retry is why this arm is \
             worded the way it is"
        );
        assert!(
            SESSION_OUT_OF_REACH
                .trim_end()
                .ends_with("stop and ask the user to open it for you."),
            "the signpost was moved after the stop, so the last thing a model reads is a place \
             to go rather than an instruction to stop"
        );
    }

    /// **The keyless arm names the header even less than the other one does.**
    ///
    /// [`SESSION_REACH_NO_KEY`] is a different state — this daemon was handed no
    /// user-action key at all (`just run-server`, a hand-run `biorouterd
    /// agent`) — and the header does not help there for the caller that arm is
    /// written for: [`refuse_unless_reachable`] admits on capability *before* it
    /// ever looks at the proof, so a caller the header would have helped never
    /// reaches this string at all.
    ///
    /// ⚠ Neither arm may carry the mechanism now (see
    /// [`the_refusal_signposts_the_operator_page_without_handing_over_a_recipe`]),
    /// and this is the worse of the two places a "be helpful to the script" edit
    /// could land: the reader here has no capability to declare, so a header
    /// offered to them is purely an invitation to guess a provider name.
    #[test]
    fn the_keyless_arm_does_not_borrow_the_capability_hint() {
        assert!(
            !SESSION_REACH_NO_KEY.contains(CALLER_PROVIDER_HEADER),
            "the keyless refusal is answering a question its reader did not ask"
        );
        // The two arms stay distinguishable, which is open question 23's whole
        // point and which a copy-paste of the hint would erode.
        assert_ne!(SESSION_OUT_OF_REACH, SESSION_REACH_NO_KEY);
    }

    /// **The oracle property, restated against the sentence that was added.**
    ///
    /// [`no_such_session_and_a_private_session_are_the_same_refusal`] already
    /// asserts the two answers are equal at every (capability, proof) pair. This
    /// asserts the other half of why that holds and will keep holding: the
    /// signpost is CONSTANT text about the caller's own situation, so there is
    /// no input from which a future edit could make it vary with the target. A
    /// sentence like "that page would have got you into this chat" would satisfy
    /// the equality test only until someone made it conditional.
    #[test]
    fn the_capability_hint_is_constant_and_never_derived_from_the_target() {
        for capability in CAPABILITIES {
            for proof in PROOFS {
                let private = refuse_unless_reachable(true, TargetTier::Private, capability, proof);
                let absent =
                    refuse_unless_reachable(true, TargetTier::Unreadable, capability, proof);
                assert_eq!(private, absent);
                if let Err(refusal) = private {
                    // Whatever it says, it is one of the two constants — the
                    // `&'static str` in `SessionOutOfReach` is what makes that
                    // checkable, and it is why the type does not carry a String.
                    assert!(
                        refusal.message == SESSION_OUT_OF_REACH
                            || refusal.message == SESSION_REACH_NO_KEY,
                        "a refusal composed per-request can vary with the target"
                    );
                }
            }
        }
        // The refusal names no part of a session. `SessionSummary` carries four
        // fields, and the guard that stood here tested for their snake_case
        // NAMES: `session_id`, `working_dir`, `privacy_tier`, `"name"`. A leak
        // arrives as a VALUE and never as the field's name, so those tests
        // could not fire on any refusal this gate is able to produce. Two were
        // dead on arrival in a way worth naming: `session_id` could not have
        // caught an id being spliced in, which is the one leak that matters
        // most here, and `"name"` had been quoted precisely so it would stop
        // tripping on the constant's own "provider name" — a guard bent to fit
        // the text it guards.
        //
        // A guard that cannot fail is not a guard. So each one below is a
        // predicate shaped like the leak it names, and each is run against a
        // positive control that really does leak that field BEFORE it is run
        // against the constants. If a control stops firing, the guard has been
        // blunted and this test says so instead of passing.
        struct LeakGuard {
            field: &'static str,
            leaks: fn(&str) -> bool,
            control: &'static str,
        }
        let guards = [
            LeakGuard {
                // A session id is `YYYYMMDD_N`, so an id spliced into a refusal
                // shows up as ASCII digits. Neither constant carries one.
                field: "id",
                leaks: |message| message.chars().any(|c| c.is_ascii_digit()),
                control: "That chat, 20260904_1, is private.",
            },
            LeakGuard {
                // An LLM-written title is arbitrary text, so the only shape it
                // reliably takes is that it has to be quoted to be readable.
                field: "name",
                leaks: |message| message.contains('"') || message.contains('\u{201c}'),
                control: "The chat \"Patient cohort review\" is private.",
            },
            LeakGuard {
                // A working directory arrives as a path.
                field: "working_dir",
                leaks: |message| message.contains('/') || message.contains('\\'),
                control: "That chat runs in /Users/someone/patients.",
            },
            LeakGuard {
                // The tier leaks by being ASSERTED. This refusal may call a
                // chat private only while offering "or there is no chat with
                // that id" in the same breath, which is the whole reason the
                // two answers are one answer.
                field: "privacy_tier",
                leaks: |message| {
                    message.contains("chat is private")
                        && !message.contains("or there is no chat with that id")
                },
                control: "That chat is private.",
            },
        ];
        for guard in guards {
            assert!(
                (guard.leaks)(guard.control),
                "the `{}` guard does not fire on a refusal that really does leak that field, so \
                 it cannot fail and is guarding nothing",
                guard.field
            );
            for message in [SESSION_OUT_OF_REACH, SESSION_REACH_NO_KEY] {
                assert!(
                    !(guard.leaks)(message),
                    "this refusal now discloses the target's `{}`, which is a fact about the \
                     chat: {message}",
                    guard.field
                );
            }
        }
    }

    /// Issue #56 Task 58, Step 3: **resolve the tier before doing anything
    /// else.** The half [`refuse_unless_reachable`]'s own tests cannot see.
    ///
    /// Ordering, not merely presence: a gate placed after the turn lock, after
    /// the agent fetch or after the transcript read hands an unproven caller the
    /// side channel the refusal is worded to withhold. Each row names the FIRST
    /// thing its handler does that touches the session, and the assertion is
    /// that the gate is earlier in the body than that.
    ///
    /// A source scan because none of these handlers can be driven cheaply from a
    /// unit test — `AppState::new()` opens the ONE session DB this binary
    /// shares. Every route on the list is also driven over HTTP by
    /// [`super::bypass_tests`] except `POST /agent/add_extension` (whose admitted
    /// arm mints a real agent), `GET|POST /knowledge/active` (a middleware, which
    /// a body scan cannot see and
    /// [`super::bypass_tests::the_knowledge_active_gate_is_actually_wired`]
    /// drives instead) and the two SD-11 turn-control routes, which are gated
    /// only on a daemon with no user-action key and so are driven by their own
    /// keyless binary, `tests/turn_control_no_user_key.rs`; this is what holds
    /// the ORDERING, which no status code can show.
    ///
    /// ⚠ **Every route added to the gated list gets a row here.** `/export`,
    /// `/events` and `/diagnostics` each shipped a gate that this table did not
    /// name, and a gate nothing names can be deleted without a red build — which
    /// is the failure the whole census exists for.
    #[test]
    fn every_gated_route_resolves_the_tier_before_it_touches_the_session() {
        let session_rs = include_str!("session.rs");
        let reply_rs = include_str!("reply.rs");
        let agent_rs = include_str!("agent.rs");
        let events_rs = include_str!("session_events.rs");
        let status_rs = include_str!("status.rs");
        let workflow_rs = include_str!("workflow.rs");
        let skills_rs = include_str!("skills.rs");
        let knowledge_rs = include_str!("knowledge.rs");
        let active_work_rs = include_str!("active_work.rs");
        let schedule_rs = include_str!("schedule.rs");
        let dictation_rs = include_str!("dictation.rs");
        let dictionary_rs = include_str!("dictionary.rs");
        let subagents_rs = include_str!("session_subagents.rs");
        let usage_limit_rs = include_str!("usage_limit.rs");
        let figures_rs = include_str!("figures.rs");
        for (src, func, gate_call, first_touch, what) in [
            // ── PR-16: a dictionary stamp read from a chat (O-35, O-36) ──
            //
            // An add's origin chat and an observation's chat are read only to stamp a
            // row: the tier the observation lands in and the institutions a private row
            // records. A read before the gate would let an add's or an observation's
            // effects say whether a chat exists and what it touched.
            (
                dictionary_rs,
                "async fn read_chat_identity(",
                "session_reach(",
                "dictation_session_facts(",
                "the stored chat's incarnation, tier and institutions",
            ),
            (
                dictionary_rs,
                "async fn read_chat_identity(",
                "session_reach(",
                "live_model(",
                "the live agent's bound model, which says whether the chat is private",
            ),
            // ── PR-15: a dictation stream into a chat (DD-29, DD-30) ──
            //
            // The stream reads the chat to decide its bias scope and, if recorded, to
            // stamp the history entry (DD-96). The facts read covers its stored tier,
            // institutions and incarnation. A refusal degrades to public terms silently.
            (
                dictation_rs,
                "async fn stream_target(",
                "session_reach(",
                "dictation_session_facts(",
                "the stored chat's incarnation, tier and institutions",
            ),
            (
                dictation_rs,
                "async fn stream_target(",
                "session_reach(",
                "peek_agent(",
                "the live agent's bound model, which says whether the chat is private",
            ),
            (
                reply_rs,
                "pub async fn reply",
                "session_reach(",
                "try_begin_turn_idempotent_with_continuation(",
                "the turn lock, whose 409 says whether this chat is busy",
            ),
            (
                reply_rs,
                "pub async fn reply",
                "new_turn_reach(",
                "prepare_client_writeback(",
                "the stored history, which a refused turn must not have read or changed",
            ),
            (
                reply_rs,
                "pub async fn reply",
                "new_turn_reach(",
                "queue_initializing_child_input(",
                "a child's queued input",
            ),
            (
                reply_rs,
                "pub async fn recover_continuation",
                "session_reach(",
                "recover_continuation_for_owner(",
                "the pending continuation ownership state",
            ),
            // SD-11: the turn-control routes. Their gate is a helper, because on
            // a daemon that holds a key the answer is the proof and on one that
            // holds none it is `authorize_agent_control` — the ordering is the
            // same either way, and it is what is asserted here.
            (
                reply_rs,
                "pub async fn recover_continuation",
                "authorize_turn_control(",
                "recover_continuation_for_owner(",
                "the pending continuation ownership state",
            ),
            (
                reply_rs,
                "pub async fn cancel_turn(",
                "authorize_turn_control(",
                "cancel_turn_bounded(",
                "the turn registry, whose answer says whether this chat is busy",
            ),
            (
                reply_rs,
                "pub async fn abandon_continuation_lease",
                "authorize_turn_control(",
                "state.abandon_continuation_lease(",
                "the continuation registry",
            ),
            (
                session_rs,
                "async fn get_session(",
                "session_reach(",
                ".get_session(&session_id,",
                "the session read, with or without conversation history",
            ),
            (
                session_rs,
                "async fn export_session(",
                "session_reach(",
                "export_session(&session_id)",
                "the transcript read, under another name",
            ),
            (
                events_rs,
                "pub async fn observe_session_events(",
                "session_reach(",
                "session_events::subscribe(",
                "the bus subscription, which would outlive the refusal, and the \
                 full-conversation snapshot frame right behind it",
            ),
            (
                status_rs,
                "async fn diagnostics(",
                "session_reach(",
                "generate_diagnostics(",
                "the diagnostics bundle, whose `session.json` IS the transcript",
            ),
            (
                agent_rs,
                "async fn agent_add_extension",
                "authorize_agent_control(",
                "get_agent(",
                "the agent fetch, which creates one if absent",
            ),
            (
                agent_rs,
                "async fn update_working_dir",
                "session_reach(",
                "try_begin_turn_idempotent(",
                "the turn lock, whose 409 says whether this chat is busy",
            ),
            // ── QA 2026-09-10: F0, M2, and the sweep F0 asked for ──
            (
                session_rs,
                "async fn delete_session(",
                "session_reach(",
                "cancel_turn_waitable(",
                "the turn cancel and the parked-card release, each an effect on the chat, \
                 ahead of the delete itself",
            ),
            (
                session_rs,
                "async fn update_session_name(",
                "session_reach(",
                ".user_provided_name(",
                "the rename",
            ),
            (
                session_rs,
                "async fn update_session_user_workflow_values(",
                "session_reach(",
                "apply_user_workflow_values(",
                "the row write and the workflow re-applied to the live agent",
            ),
            (
                session_rs,
                "async fn edit_message(",
                "session_reach(",
                "edit_in_place(",
                "the in-place truncation",
            ),
            (
                session_rs,
                "async fn get_session_extensions(",
                "session_reach(",
                "session_extensions(",
                "the row read that names the chat's extensions",
            ),
            (
                session_rs,
                "async fn get_session_usage(",
                "session_reach(",
                "get_session_model_usage(",
                "the usage read, whose 200/404 said whether the id existed",
            ),
            (
                usage_limit_rs,
                "async fn reach_chat(",
                "session_reach(",
                ".get_session(",
                "the row read, whose 404 said whether the id existed",
            ),
            (
                usage_limit_rs,
                "pub async fn get_session_usage_limit(",
                "reach_chat(",
                "usage_limit_state(",
                "the limit and spend read",
            ),
            (
                usage_limit_rs,
                "pub async fn put_session_usage_limit(",
                "reach_chat(",
                "set_for_session(",
                "the per-chat limit write",
            ),
            (
                figures_rs,
                "pub async fn set_figure_look(",
                "reach_chat(",
                "figure_looks::set(",
                "the figure's look write, which the chat's model is told of",
            ),
            (
                subagents_rs,
                "pub async fn get_session_subagents(",
                "session_reach(",
                "get_session(",
                "the parent's row read, whose 404 said whether the id existed",
            ),
            (
                agent_rs,
                "async fn get_tools(",
                "session_reach(",
                "permission_editor_tools(",
                "the agent fetch, which mints an agent for the chat",
            ),
            (
                agent_rs,
                "async fn get_callable_tool_count(",
                "session_reach(",
                // The delegate, which is where the agent fetch lives: the gate is
                // in the wrapper so the refusal keeps its own plain-text body
                // rather than this route's JSON envelope, exactly as `get_tools`
                // does beside it.
                "model_visible_tool_count(",
                "the agent fetch, which mints an agent for the chat",
            ),
            (
                workflow_rs,
                "async fn create_workflow(",
                "session_reach(",
                "workflow_from_session(",
                "the transcript load and the model that summarises it",
            ),
            (
                skills_rs,
                "pub async fn set_session_skills(",
                "session_reach(",
                "session_skills::apply_clearing(",
                "the per-chat skill write",
            ),
            (
                knowledge_rs,
                "pub async fn ingest_conversation(",
                "session_reach(",
                ".get_session(sid, true)",
                "the transcript load",
            ),
            // ── Running work: named by its own handle, gated on its chat ──
            (
                active_work_rs,
                "async fn cancel_active_work(",
                "work_reach(",
                "kill_running_job_in_session(",
                "the scheduler's kill of the run",
            ),
            (
                active_work_rs,
                "async fn cancel_active_work(",
                "work_reach(",
                "active_work().cancel(",
                "the registry's cancel action, which kills a process group or trips a turn",
            ),
            // ── The same run, named by its SCHEDULE id instead of its work handle ──
            //
            // ⚠ Without this row the gate above protects nothing for the
            // `sched:` arm: `POST /schedule/{id}/kill` reaches the identical
            // `Scheduler` by the identical schedule id, so a caller refused at
            // `/active_work/{id}/cancel` re-issued the request one URL over and
            // stopped the run anyway. A gate a one-word change of URL routes
            // around reads as protection while being none.
            (
                schedule_rs,
                "pub async fn kill_running_job(",
                "work_reach(",
                "kill_running_job_in_session(",
                "the scheduler's kill of the run",
            ),
            (
                schedule_rs,
                "pub async fn inspect_running_job(",
                "work_reach(",
                "InspectJobResponse {",
                "the response naming the chat the run is in, and when it started",
            ),
            // ── A schedule's WORK: every write that creates, runs, re-times,
            //    pauses, resumes or removes it ──
            //
            // ⚠ The gate must precede the scheduler call, whose own refusals —
            // "already running", "cannot pause a running schedule", "no such
            // job" — would otherwise answer an unproven caller first.
            (
                schedule_rs,
                "async fn create_schedule(",
                "schedule_reach(",
                ".add_scheduled_job(",
                "the scheduler's add, which writes the schedule and copies its workflow",
            ),
            (
                schedule_rs,
                "async fn run_now_handler(",
                "schedule_reach(",
                ".run_now_armed(&id",
                "the run itself, a new chat bound to the schedule's model",
            ),
            (
                schedule_rs,
                "async fn pause_schedule(",
                "schedule_reach(",
                "scheduler.pause_schedule(",
                "the pause, and its 'cannot pause a running schedule'",
            ),
            (
                schedule_rs,
                "async fn unpause_schedule(",
                "schedule_reach(",
                ".unpause_schedule_armed(&id",
                "the resume, which re-arms unattended runs",
            ),
            (
                schedule_rs,
                "async fn update_schedule(",
                "schedule_reach(",
                ".update_schedule_armed(&id",
                "the re-time, and the job it answers with",
            ),
            (
                schedule_rs,
                "async fn delete_schedule(",
                "schedule_reach(",
                ".remove_scheduled_job(",
                "the removal of the schedule and its workflow copy",
            ),
            // ── The same scheduler, reached by a WORKFLOW's id ──
            (
                workflow_rs,
                "async fn schedule_workflow(",
                "schedule_reach(",
                ".schedule_workflow_armed(file_path",
                "the scheduler's add, re-time or removal for that workflow",
            ),
        ] {
            let handler = body_of(src, func);
            let gate = handler.find(gate_call).unwrap_or_else(|| {
                panic!("{func} does not consult its session-reach gate (`{gate_call}`)")
            });
            let touch = handler
                .find(first_touch)
                .unwrap_or_else(|| panic!("`{first_touch}` is no longer in {func}"));
            assert!(
                gate < touch,
                "{func} reaches {what} before it resolves the target session's tier"
            );
        }

        // The legacy dictionary path must delegate before touching session data itself.
        let (_, legacy_read) = body_of(dictionary_rs, "async fn read_chat(")
            .split_once('{')
            .expect("the legacy dictionary reader has a body");
        assert_eq!(
            legacy_read.trim(),
            "read_chat_identity(state, session_id, headers, None).await"
        );

        // The OVER-READ controls, so the scan is provably not vacuous: a handler
        // in each file whose body does not name the gate must come back without
        // it, or `body_of` is over-reading past a function end and every
        // assertion above is passing on someone else's body.
        //
        // ⚠ **"Does not name the gate" is not "is not gated", and two of these
        // rows are the difference.** `update_agent_provider` and
        // `agent_remove_extension` ARE gated — through
        // `agent::authorize_agent_control`, which calls `session_reach` and then
        // reads the row — and measured live against a private session each
        // answers 403 without the capability header and proceeds with it. They
        // are controls for the EXTRACTOR, not exemptions from the gate, and the
        // comment here said otherwise until 2026-09-04. `interrupt` requires
        // the user's proof instead of reach — on a keyless daemon too, which is
        // the one way it differs from the Stop beside it (SD-11a,
        // `reply::steer_refusal`) — so it is a genuinely ungated control, and
        // `pub fn routes(` sits on the far side of the rows reply.rs
        // contributes. `get_session_extensions` was this file's other ungated
        // control until QA's 2026-09-10 sweep gated it, which is why it can no
        // longer serve as one. `running_sessions` replaced it and has now gone
        // the same way: the 2026-09-12 serve sweep measured it naming every
        // private chat holding a turn to a secret-only caller, so it filters
        // through `http_caller`/`lists_work` and is no longer ungated either.
        // `get_session_insights` — a machine-wide aggregate that names no chat
        // — and `pub fn routes(` replace the pair, on the two sides of this
        // file's gated handlers.
        //
        // BOTH sides in `agent.rs`: `agent_remove_extension` sits after the two
        // gated handlers' neighbourhood and `update_agent_provider` before it,
        // and a control on one side only passes against an extractor that
        // over-reads towards the other.
        for (src, control) in [
            (reply_rs, "fn attach_names_a_missing_turn("),
            (reply_rs, "pub async fn interrupt"),
            (reply_rs, "pub fn routes("),
            (session_rs, "async fn get_session_insights("),
            (session_rs, "pub fn routes("),
            (agent_rs, "async fn agent_remove_extension"),
            (agent_rs, "async fn update_agent_provider"),
            (dictionary_rs, "async fn read_chat("),
            // BOTH sides in the two files this sweep added, for the same reason:
            // `system_info` sits before `diagnostics` and `routes` after it,
            // `bus_lag_resync_frame` before `observe_session_events` and `routes`
            // after it.
            (events_rs, "pub(crate) async fn bus_lag_resync_frame"),
            (events_rs, "pub fn routes("),
            (status_rs, "async fn system_info("),
            (status_rs, "pub fn routes("),
            // `schedule.rs` needs controls BETWEEN its gated handlers now, since
            // nearly every handler there is gated. `pause_schedule` served until
            // 2026-09-14, when it was gated itself. `create_schedule_status`
            // sits between `create_schedule` and `delete_schedule`,
            // `sessions_handler` (a listing: `lists_session`, no gate) directly
            // before `pause_schedule`, and `routes` after `inspect_running_job`.
            (schedule_rs, "fn create_schedule_status("),
            (schedule_rs, "async fn sessions_handler("),
            (schedule_rs, "pub fn routes("),
            // `routes` sits after the one gated handler in this file, and
            // `visible_roster` between them.
            (subagents_rs, "pub(crate) fn visible_roster("),
            (subagents_rs, "pub fn routes("),
        ] {
            // Every spelling the rows above use, so a control is a control for
            // every row it could be over-reading into.
            let body = body_of(src, control);
            for gate in [
                "session_reach(",
                "authorize_turn_control(",
                "work_reach(",
                "schedule_reach(",
            ] {
                assert!(
                    !body.contains(gate),
                    "the body scan is over-reading: {control} is not on the gated list and \
                     reported the gate (`{gate}`)"
                );
            }
        }
    }

    // ─── QA 2026-09-10: the caller, the knowledge-base target, the words ───

    fn caller(
        stated: ProviderTier,
        served_operator: ProviderTier,
        proof: UserActionProof,
    ) -> HttpCaller {
        HttpCaller {
            enforced: true,
            stated,
            served_operator,
            proof,
            served_person: false,
        }
    }

    /// DD-30: dictation standing is the proof or a stated private provider, and
    /// never a `serve` daemon's operator tier, which SD-10 keeps to listings and
    /// knowledge bases.
    #[test]
    fn dictation_standing_reads_the_proof_and_the_stated_provider_only() {
        use ProviderTier::{Private, Public};
        use UserActionProof::{NoKeyInstalled, Proven, Unproven};
        for (stated, served, proof, want) in [
            (Public, Public, Proven, true),
            (Private, Public, Unproven, true),
            (Private, Public, NoKeyInstalled, true),
            (Public, Private, Unproven, false),
            (Public, Private, NoKeyInstalled, false),
            (Public, Public, Unproven, false),
            (Public, Public, NoKeyInstalled, false),
        ] {
            assert_eq!(
                caller(stated, served, proof)
                    .dictation_standing()
                    .is_private(),
                want,
                "{stated:?} {served:?} {proof:?}"
            );
        }
    }

    /// A listing admits exactly what the singular gate admits, at every corner
    /// — so it can never tell a caller more than per-id probing does, and never
    /// less than the desktop app and a private program are owed.
    #[test]
    fn a_listing_is_the_singular_gate_applied_row_by_row() {
        for stated in CAPABILITIES {
            for proof in PROOFS {
                let who = caller(stated, ProviderTier::Public, proof);
                for classification in [
                    SessionClassification::Public,
                    SessionClassification::Private,
                ] {
                    assert_eq!(
                        who.lists_session(classification),
                        refuse_unless_reachable(
                            true,
                            TargetTier::from(classification),
                            stated,
                            proof
                        )
                        .is_ok(),
                        "{stated:?} {proof:?} {classification:?}"
                    );
                }
            }
        }
        // The two shapes QA cares about, spelled out.
        let secret_only = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::Unproven,
        );
        assert!(secret_only.lists_session(SessionClassification::Public));
        assert!(!secret_only.lists_session(SessionClassification::Private));
        let desktop = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::Proven,
        );
        assert!(desktop.lists_session(SessionClassification::Private));
    }

    /// A serve daemon's own interface keeps the reach its operator's provider
    /// implies on the surfaces this type serves — and a serve daemon on a public
    /// provider gives it none, which is the same answer as a secret-only caller.
    #[test]
    fn the_served_operator_standing_is_a_capability_and_only_that() {
        let private_operator = caller(
            ProviderTier::Public,
            ProviderTier::Private,
            UserActionProof::NoKeyInstalled,
        );
        assert!(private_operator.lists_session(SessionClassification::Private));
        let public_operator = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::NoKeyInstalled,
        );
        assert!(!public_operator.lists_session(SessionClassification::Private));
        assert!(public_operator.lists_session(SessionClassification::Public));
    }

    // ─── Running work (`GET /active_work`, `POST /active_work/{id}/cancel`) ───

    /// A store of this test's own with one public and one private chat, so the
    /// corners below cannot meet a row another test left in the binary's
    /// shared sandbox store, and no `AppState` has to be built.
    async fn store_with_a_public_and_a_private_chat(
    ) -> (tempfile::TempDir, SessionManager, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut ids = Vec::new();
        for label in ["public", "private"] {
            let session = manager
                .create_session(
                    std::path::PathBuf::from("/tmp/session_reach_running_work"),
                    format!("Running work {label} (test fixture)"),
                    biorouter::session::SessionType::User,
                )
                .await
                .unwrap();
            ids.push(session.id);
        }
        manager
            .update(&ids[1])
            .provider_name("versa_azure")
            .model_config(biorouter::model::ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
        let private = ids.pop().unwrap();
        let public = ids.pop().unwrap();
        (dir, manager, public, private)
    }

    /// `lists_work` answers a caller admitted to an `Unreadable` target without
    /// reading the store. That is only sound if being admitted there means
    /// being admitted to every target, so it is checked at every corner rather
    /// than argued — including the served-operator standing and the switch.
    #[test]
    fn the_listing_fast_path_admits_nothing_the_row_check_refuses() {
        for enforced in [true, false] {
            for stated in CAPABILITIES {
                for served_operator in CAPABILITIES {
                    for proof in PROOFS {
                        let who = HttpCaller {
                            enforced,
                            stated,
                            served_operator,
                            proof,
                            served_person: false,
                        };
                        if !who.admits(TargetTier::Unreadable) {
                            continue;
                        }
                        for tier in [
                            TargetTier::Public,
                            TargetTier::Private,
                            TargetTier::Unreadable,
                        ] {
                            assert!(
                                who.admits(tier),
                                "the fast path would show {who:?} a {tier:?} row the row check \
                                 refuses"
                            );
                        }
                    }
                }
            }
        }
    }

    /// A row of running work is listed exactly when its chat would be, at
    /// every (switch, capability, served standing, proof) corner, resolved
    /// against a real store: its chat's tier when the chat reads, `Unreadable`
    /// when it does not — and `Unreadable` when the row names no chat at all.
    ///
    /// ⚠ The last pair is the decision this test exists for, asserted as an
    /// EQUALITY: work that names no chat is listed to exactly the callers that
    /// would be shown a chat that is not there, which is to say the callers
    /// shown private chats. A vaguer assertion ("a secret-only caller does not
    /// see it") passes against an implementation that shows it to one more.
    #[tokio::test]
    async fn a_row_of_running_work_is_listed_exactly_as_its_chat_would_be() {
        let (_dir, manager, public, private) = store_with_a_public_and_a_private_chat().await;
        let owners = [
            (Some(public.as_str()), TargetTier::Public),
            (Some(private.as_str()), TargetTier::Private),
            (Some("29990101_99999"), TargetTier::Unreadable),
            (None, TargetTier::Unreadable),
        ];
        for enforced in [true, false] {
            for stated in CAPABILITIES {
                for served_operator in CAPABILITIES {
                    for proof in PROOFS {
                        let who = HttpCaller {
                            enforced,
                            stated,
                            served_operator,
                            proof,
                            served_person: false,
                        };
                        for (owner, tier) in owners {
                            assert_eq!(
                                who.lists_work(&manager, owner).await,
                                refuse_unless_reachable(enforced, tier, who.capability(), proof)
                                    .is_ok(),
                                "{who:?} {owner:?}"
                            );
                        }
                        assert_eq!(
                            who.lists_work(&manager, None).await,
                            who.lists_work(&manager, Some("29990101_99999")).await,
                            "{who:?}: work that names no chat is listed differently from work \
                             whose chat is not there"
                        );
                    }
                }
            }
        }
        // The shape QA measured, spelled out.
        let secret_only = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::Unproven,
        );
        assert!(
            secret_only
                .lists_work(&manager, Some(public.as_str()))
                .await
        );
        assert!(
            !secret_only
                .lists_work(&manager, Some(private.as_str()))
                .await
        );
        assert!(!secret_only.lists_work(&manager, None).await);
    }

    /// The cancel's gate IS the read's: for a chat, the same call; for work
    /// that names no chat (and a handle that names nothing), the answer the
    /// read gives a chat that is not there — byte for byte, status and words,
    /// for every header a caller can send.
    #[tokio::test]
    async fn stopping_running_work_is_refused_exactly_as_reading_its_chat_is() {
        use crate::routes::session::diverge_tests::{
            install_test_user_action_key, TEST_USER_ACTION_KEY,
        };
        install_test_user_action_key();
        let (_dir, manager, public, private) = store_with_a_public_and_a_private_chat().await;
        let header_sets: [&[(&str, &str)]; 4] = [
            &[],
            &[("X-User-Action", TEST_USER_ACTION_KEY)],
            &[(CALLER_PROVIDER_HEADER, "versa_azure")],
            &[(CALLER_PROVIDER_HEADER, "anthropic")],
        ];
        for pairs in header_sets {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(
                    axum::http::HeaderName::try_from(*name).unwrap(),
                    value.parse().unwrap(),
                );
            }
            for chat in [&public, &private] {
                assert_eq!(
                    work_reach(&manager, Some(chat.as_str()), &headers).await,
                    session_reach(&manager, chat, &headers).await,
                    "{pairs:?}: stopping a chat's work is not gated exactly as reading it"
                );
            }
            assert_eq!(
                work_reach(&manager, None, &headers).await,
                session_reach(&manager, "29990101_99999", &headers).await,
                "{pairs:?}: work that names no chat is not refused as a chat that is not there"
            );
        }
        // …which refuses a secret-only caller in the read's own words.
        assert_eq!(
            work_reach(&manager, None, &HeaderMap::new()).await,
            Err(SessionOutOfReach {
                status: StatusCode::FORBIDDEN,
                message: SESSION_OUT_OF_REACH,
            })
        );
        assert!(
            work_reach(&manager, Some(public.as_str()), &HeaderMap::new())
                .await
                .is_ok()
        );
    }

    /// ⚠ **The transcript gate never reads the served-operator standing**, and
    /// this is the assertion that keeps it so: feeding it there would admit a
    /// serve daemon's browser to private transcripts it has always been refused
    /// — the one direction this change may not move. `session_reach` resolves
    /// its capability from the header alone; the served input is read by
    /// `http_caller`, which `session_reach` does not call.
    #[test]
    fn the_transcript_gate_does_not_read_the_served_operator_standing() {
        let session_reach_body = crate::routes::body_of(
            include_str!("session_reach.rs"),
            "pub async fn session_reach(",
        );
        assert!(
            !session_reach_body.contains("served_operator")
                && !session_reach_body.contains("http_caller("),
            "the transcript gate now reads the serve operator's standing, which would admit a \
             browser to private transcripts it was always refused"
        );
        assert!(session_reach_body.contains("caller_capability(headers)"));
    }

    /// SD-20 gives the served person the dictation history and nothing else: the
    /// transcript gate must never read it, or a `serve` page would reach private chats it
    /// has always been refused. `http_caller` samples it, and `session_reach` does not call
    /// `http_caller` (pinned above).
    #[test]
    fn the_transcript_gate_does_not_read_the_served_person() {
        let source = include_str!("session_reach.rs");
        let session_reach_body = crate::routes::body_of(source, "pub async fn session_reach(");
        assert!(
            !session_reach_body.contains("served_person")
                && !session_reach_body.contains("is_the_person")
                && !session_reach_body.contains("http_caller("),
            "the transcript gate now reads the served person, which SD-20 keeps to the \
             dictation history"
        );
        // The served person reaches the history's decisions through `is_the_person`
        // alone, and no other method of this type reads it. Each method's code lines
        // (comments left out) are read from its signature to the next one.
        let imp = crate::routes::body_of(source, "\nimpl HttpCaller {");
        let mut methods: Vec<(String, String)> = Vec::new();
        for line in imp.lines() {
            let signature = ["    pub async fn ", "    pub fn ", "    fn "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix));
            if let Some(rest) = signature {
                let name = rest.split(['(', '<']).next().unwrap_or_default();
                methods.push((name.to_string(), String::new()));
            } else if !line.trim_start().starts_with("//") {
                if let Some((_, code)) = methods.last_mut() {
                    code.push_str(line);
                    code.push('\n');
                }
            }
        }
        assert!(
            methods.len() >= 12,
            "the method scan read only {} methods of `impl HttpCaller`",
            methods.len()
        );
        let mut readers: Vec<&str> = methods
            .iter()
            .filter(|(_, code)| code.contains("served_person") || code.contains("is_the_person()"))
            .map(|(name, _)| name.as_str())
            .collect();
        readers.sort_unstable();
        assert_eq!(
            readers,
            [
                "authorizes_dictation_history_write",
                "is_the_person",
                "lists_dictation_history_entry",
                "records_dictation_history",
            ],
            "a decision outside the dictation history reads the served person"
        );
    }

    fn history_caller(
        enforced: bool,
        stated: ProviderTier,
        served_operator: ProviderTier,
        proof: UserActionProof,
        served_person: bool,
    ) -> HttpCaller {
        HttpCaller {
            enforced,
            stated,
            served_operator,
            proof,
            served_person,
        }
    }

    /// 7.1 of the history design: public entries to every caller; private entries to the
    /// person (the proof, or the served person on a daemon with no key) and, with tiers
    /// switched off, to everyone. A stated private capability and the served operator's
    /// private tier are a model's and a host's, and list no private entry.
    #[test]
    fn the_dictation_history_is_listed_to_the_person_alone() {
        use ProviderTier::{Private, Public};
        use UserActionProof::{NoKeyInstalled, Proven, Unproven};
        for enforced in [true, false] {
            for stated in CAPABILITIES {
                for served_operator in CAPABILITIES {
                    for proof in PROOFS {
                        for served_person in [false, true] {
                            let who = history_caller(
                                enforced,
                                stated,
                                served_operator,
                                proof,
                                served_person,
                            );
                            let person = match proof {
                                Proven => true,
                                NoKeyInstalled => served_person,
                                Unproven => false,
                            };
                            let case = format!(
                                "{enforced} {stated:?} {served_operator:?} {proof:?} {served_person}"
                            );
                            assert!(
                                who.lists_dictation_history_entry(EntryTier::Public),
                                "{case}"
                            );
                            assert_eq!(
                                who.lists_dictation_history_entry(EntryTier::Private),
                                !enforced || person,
                                "{case}"
                            );
                            assert_eq!(who.records_dictation_history(), person, "{case}");
                        }
                    }
                }
            }
        }
        // The two inputs the dictionary's listing honours, named outright.
        let stated_private = history_caller(true, Private, Public, Unproven, false);
        assert!(stated_private.lists_dictionary_entry(EntryTier::Private));
        assert!(!stated_private.lists_dictation_history_entry(EntryTier::Private));
        let private_host_page = history_caller(true, Public, Private, NoKeyInstalled, false);
        assert!(private_host_page.lists_dictionary_entry(EntryTier::Private));
        assert!(!private_host_page.lists_dictation_history_entry(EntryTier::Private));
    }

    /// The keyed and keyless write rules, from the request alone.
    #[test]
    fn the_dictation_history_write_rules() {
        use ProviderTier::{Private, Public};
        use UserActionProof::{NoKeyInstalled, Proven, Unproven};
        let raise = || HistoryWrite::Settings {
            raising: Some("--keep on".to_string()),
        };
        let lower = HistoryWrite::Settings { raising: None };
        let tier = HistoryWrite::TierChange {
            to: EntryTier::Public,
        };
        let writes = [HistoryWrite::Entries, tier.clone(), raise(), lower.clone()];

        // A daemon that holds a key: the proof for everything, the agent sentence else,
        // whatever capability the request states.
        for stated in CAPABILITIES {
            let person = history_caller(true, stated, Public, Proven, false);
            let agent = history_caller(true, stated, Public, Unproven, true);
            for write in &writes {
                for entry in [None, Some(EntryTier::Public), Some(EntryTier::Private)] {
                    assert!(person
                        .authorizes_dictation_history_write(write, entry)
                        .is_ok());
                    let refused = agent
                        .authorizes_dictation_history_write(write, entry)
                        .unwrap_err();
                    assert_eq!(
                        (refused.status, refused.code),
                        (StatusCode::FORBIDDEN, "agent")
                    );
                    assert_eq!(
                        refused.message,
                        super::super::dictation_history::MSG_HISTORY_AGENT
                    );
                }
            }
        }

        // A daemon that holds none: the served person may do everything.
        let served = history_caller(true, Public, Public, NoKeyInstalled, true);
        for write in &writes {
            for entry in [None, Some(EntryTier::Public), Some(EntryTier::Private)] {
                assert!(served
                    .authorizes_dictation_history_write(write, entry)
                    .is_ok());
            }
        }
        // Anyone else holding the secret, even on a private host: deletes of what it may
        // list and lowered settings; tier changes and raises with the host sentences.
        for served_operator in CAPABILITIES {
            let secret = history_caller(true, Private, served_operator, NoKeyInstalled, false);
            assert!(secret
                .authorizes_dictation_history_write(&HistoryWrite::Entries, None)
                .is_ok());
            assert!(secret
                .authorizes_dictation_history_write(&HistoryWrite::Entries, Some(EntryTier::Public))
                .is_ok());
            let hidden = secret
                .authorizes_dictation_history_write(
                    &HistoryWrite::Entries,
                    Some(EntryTier::Private),
                )
                .unwrap_err();
            assert_eq!(hidden, super::super::dictation_history::not_found());
            assert!(secret
                .authorizes_dictation_history_write(&lower, None)
                .is_ok());
            let tier_refusal = secret
                .authorizes_dictation_history_write(&tier, None)
                .unwrap_err();
            assert_eq!(tier_refusal.code, "host_tier");
            assert_eq!(
                tier_refusal.message,
                "Do this on the server: `biorouter dictation history publicize <id>` (as the \
                 service user)."
            );
            let settings_refusal = secret
                .authorizes_dictation_history_write(&raise(), None)
                .unwrap_err();
            assert_eq!(settings_refusal.code, "host_settings");
            assert_eq!(
                settings_refusal.message,
                "Do this on the server: `biorouter dictation history settings --keep on` (as \
                 the service user)."
            );
        }
    }

    /// A knowledge base's target, at each of its corners: a private base; a
    /// public one; one that does not exist; and an id that could not name one.
    /// The last two are answered as the first, to a caller that proves nothing.
    #[test]
    fn a_knowledge_base_target_answers_absent_and_malformed_as_private() {
        let root = tempfile::tempdir().unwrap();
        let svc =
            biorouter_mcp::knowledge::service::KnowledgeService::new(root.path().to_path_buf());
        svc.create_base("notes", "Notes", None).unwrap();
        svc.create_base("omop", "OMOP", None).unwrap();
        biorouter_mcp::knowledge::tier::raise_unlocked(root.path(), "omop", true).unwrap();

        assert_eq!(
            knowledge_base_tier(root.path(), "notes"),
            TargetTier::Public
        );
        assert_eq!(
            knowledge_base_tier(root.path(), "omop"),
            TargetTier::Private
        );
        assert_eq!(
            knowledge_base_tier(root.path(), "no-such-base"),
            TargetTier::Unreadable
        );
        for malformed in ["../sessions", "Bad--Id", "", "a/b"] {
            assert_eq!(
                knowledge_base_tier(root.path(), malformed),
                TargetTier::Unreadable,
                "{malformed:?}"
            );
        }

        let secret_only = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::Unproven,
        );
        let private_refusal = secret_only
            .reach_knowledge_base(root.path(), "omop")
            .unwrap_err();
        assert_eq!(private_refusal.message, KNOWLEDGE_BASE_OUT_OF_REACH);
        assert_eq!(private_refusal.status, StatusCode::FORBIDDEN);
        for other in ["no-such-base", "../sessions"] {
            assert_eq!(
                secret_only.reach_knowledge_base(root.path(), other),
                Err(private_refusal),
                "{other:?} was answered differently from a private base"
            );
        }
        assert!(secret_only
            .reach_knowledge_base(root.path(), "notes")
            .is_ok());

        // The person at the keyboard reaches all of them; the handler then tells
        // them the truth about the absent and malformed ones.
        let desktop = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::Proven,
        );
        for id in ["omop", "notes", "no-such-base", "../sessions"] {
            assert!(
                desktop.reach_knowledge_base(root.path(), id).is_ok(),
                "{id}"
            );
        }

        // A keyless daemon says so in the knowledge base's words.
        let keyless = caller(
            ProviderTier::Public,
            ProviderTier::Public,
            UserActionProof::NoKeyInstalled,
        );
        assert_eq!(
            keyless
                .reach_knowledge_base(root.path(), "omop")
                .unwrap_err()
                .message,
            KNOWLEDGE_BASE_REACH_NO_KEY
        );

        // DR-15: with tiers off nothing is refused — not even the absent id, so a
        // user who opted out still gets their 404 from the handler.
        let off = HttpCaller {
            enforced: false,
            ..secret_only
        };
        for id in ["omop", "no-such-base"] {
            assert!(off.reach_knowledge_base(root.path(), id).is_ok(), "{id}");
        }
    }

    /// The knowledge-base refusals obey every rule the chat ones do, checked by
    /// the same predicates: fixed text, no digit, quote or path, the stop
    /// clause last, the operator page named without the header, and neither
    /// renderer marker.
    #[test]
    fn the_knowledge_base_refusals_keep_every_rule_the_chat_refusals_keep() {
        for message in [KNOWLEDGE_BASE_OUT_OF_REACH, KNOWLEDGE_BASE_REACH_NO_KEY] {
            assert!(!message.chars().any(|c| c.is_ascii_digit()), "{message}");
            assert!(
                !message.contains('"') && !message.contains('\u{201c}'),
                "{message}"
            );
            assert!(
                !message.contains('/') && !message.contains('\\'),
                "{message}"
            );
            assert!(!message.contains(CALLER_PROVIDER_HEADER), "{message}");
            assert!(!message.contains("versa_azure"), "{message}");
            assert!(
                !message.contains(biorouter::privacy::refusal::USER_ACTION_REFUSAL_MARKER),
                "{message}"
            );
            assert!(
                !message.contains(crate::routes::session::COPY_OF_PRIVATE_REFUSAL_MARKER),
                "{message}"
            );
            // It may call a base private only while offering "no such base".
            assert!(
                !message.contains("base is private")
                    || message.contains("or there is no knowledge base with that id"),
                "{message}"
            );
        }
        let doc = include_str!("../../../../docs/deployment/programmatic-session-access.md");
        let title = doc
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("# "))
            .unwrap();
        assert!(KNOWLEDGE_BASE_OUT_OF_REACH.contains(title));
        assert!(KNOWLEDGE_BASE_OUT_OF_REACH.contains(
            "Do not retry as you are; the same call will be refused again, and no setting, hook \
             or permission mode changes it."
        ));
        assert!(KNOWLEDGE_BASE_OUT_OF_REACH
            .trim_end()
            .ends_with("stop and ask the user to open it for you."));
        // "Started without a user-action key" is what the keyless knowledge-base
        // tier binary keys on, and what a serve operator's browser reads.
        assert!(KNOWLEDGE_BASE_REACH_NO_KEY.contains("started without a user-action key"));
        assert_ne!(KNOWLEDGE_BASE_OUT_OF_REACH, SESSION_OUT_OF_REACH);
        assert_ne!(KNOWLEDGE_BASE_REACH_NO_KEY, SESSION_REACH_NO_KEY);
    }

    // ─── Schedules: the writes (`schedule_reach`) ───

    /// A schedule's work, at every corner: private when a chat it names is,
    /// unreadable when one cannot be read, private when its runs use a private
    /// model — and public ONLY when none of those holds.
    ///
    /// ⚠ The last row is the one a stricter-looking implementation loses. A gate
    /// that answered every schedule as private would pass every refusal test in
    /// the tree and refuse the whole Schedules surface of an install configured
    /// with a public model to every client that has never sent a header.
    ///
    /// The reduction is `biorouter::scheduler::ScheduleWork::reduce` — the ONE
    /// definition the `/schedule` and `/loop` slash verbs share — so this drives
    /// it through the mapping `schedule_reach` answers with.
    #[test]
    fn a_schedules_work_is_private_when_a_chat_it_names_or_the_model_it_runs_is() {
        use biorouter::scheduler::ScheduleWork;
        use TargetTier::{Private, Public, Unreadable};
        let schedule_target = |chats: Vec<TargetTier>, run_model: ProviderTier| -> TargetTier {
            ScheduleWork::reduce(
                run_model,
                chats.into_iter().map(|chat| match chat {
                    Public => ScheduleWork::Public,
                    Private => ScheduleWork::Private,
                    Unreadable => ScheduleWork::Unreadable,
                }),
            )
            .into()
        };
        let cases: [(&[TargetTier], ProviderTier, TargetTier); 10] = [
            (&[], ProviderTier::Public, Public),
            (&[], ProviderTier::Private, Private),
            (&[Public], ProviderTier::Public, Public),
            (&[Public, Public], ProviderTier::Public, Public),
            (&[Private], ProviderTier::Public, Private),
            (&[Public, Private], ProviderTier::Public, Private),
            (&[Public], ProviderTier::Private, Private),
            (&[Unreadable], ProviderTier::Public, Unreadable),
            (&[Private, Unreadable], ProviderTier::Private, Unreadable),
            (&[Unreadable, Public], ProviderTier::Public, Unreadable),
        ];
        for (chats, run_model, expected) in cases {
            assert_eq!(
                schedule_target(chats.to_vec(), run_model),
                expected,
                "{chats:?} on a {run_model:?} model"
            );
        }
    }

    /// The schedule refusals obey every rule the chat and knowledge-base ones
    /// do, checked by the same predicates.
    #[test]
    fn the_schedule_refusals_keep_every_rule_the_chat_refusals_keep() {
        for message in [SCHEDULE_OUT_OF_REACH, SCHEDULE_REACH_NO_KEY] {
            assert!(!message.chars().any(|c| c.is_ascii_digit()), "{message}");
            assert!(
                !message.contains('"') && !message.contains('\u{201c}'),
                "{message}"
            );
            assert!(
                !message.contains('/') && !message.contains('\\'),
                "{message}"
            );
            assert!(!message.contains(CALLER_PROVIDER_HEADER), "{message}");
            assert!(!message.contains("versa_azure"), "{message}");
            assert!(
                !message.contains(biorouter::privacy::refusal::USER_ACTION_REFUSAL_MARKER),
                "{message}"
            );
            assert!(
                !message.contains(crate::routes::session::COPY_OF_PRIVATE_REFUSAL_MARKER),
                "{message}"
            );
            // It may call a schedule's work private only while offering "no
            // such schedule", and it never calls a CHAT private at all.
            assert!(
                !message.contains("work is private")
                    || message.contains("or there is no schedule with that id")
                    || message.contains("started without a user-action key"),
                "{message}"
            );
            assert!(!message.contains("chat is private"), "{message}");
        }
        let doc = include_str!("../../../../docs/deployment/programmatic-session-access.md");
        let title = doc
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("# "))
            .unwrap();
        assert!(SCHEDULE_OUT_OF_REACH.contains(title));
        assert!(SCHEDULE_OUT_OF_REACH.contains(
            "Do not retry as you are; the same call will be refused again, and no setting, hook \
             or permission mode changes it."
        ));
        assert!(SCHEDULE_OUT_OF_REACH
            .trim_end()
            .ends_with("stop and ask the user to change it for you."));
        assert!(SCHEDULE_REACH_NO_KEY.contains("started without a user-action key"));
        for (schedule, other) in [
            (SCHEDULE_OUT_OF_REACH, SESSION_OUT_OF_REACH),
            (SCHEDULE_OUT_OF_REACH, KNOWLEDGE_BASE_OUT_OF_REACH),
            (SCHEDULE_REACH_NO_KEY, SESSION_REACH_NO_KEY),
            (SCHEDULE_REACH_NO_KEY, KNOWLEDGE_BASE_REACH_NO_KEY),
        ] {
            assert_ne!(schedule, other);
        }
        // The mapping changes the words and nothing else: the arm, the status
        // and the fact of a refusal are `refuse_unless_reachable`'s.
        for proof in [UserActionProof::Unproven, UserActionProof::NoKeyInstalled] {
            let refusal =
                refuse_unless_reachable(true, TargetTier::Private, ProviderTier::Public, proof)
                    .unwrap_err();
            let worded = refusal.for_schedule();
            assert_eq!(worded.status, refusal.status);
            assert_eq!(
                worded.message,
                if proof == UserActionProof::NoKeyInstalled {
                    SCHEDULE_REACH_NO_KEY
                } else {
                    SCHEDULE_OUT_OF_REACH
                }
            );
        }
    }

    /// The knowledge route's gate is a middleware, so the scan above cannot see
    /// it — but the wiring can still be lost in a refactor of `configure`, and a
    /// layer that is never applied is a security control that silently does
    /// nothing.
    ///
    /// `the_knowledge_active_gate_is_actually_wired` is what proves it FIRES;
    /// this is the cheap tripwire that survives a move of that test.
    #[test]
    fn the_knowledge_router_carries_the_reach_gate() {
        let mod_rs = include_str!("mod.rs");
        let configure = body_of(mod_rs, "pub fn configure");
        assert!(
            configure.contains("session_reach::gate_knowledge_active"),
            "the knowledge router no longer carries the session-reach gate"
        );
    }

    // The router-shape scan that used to live here — "every `{id}` route sits
    // behind `gate_knowledge_base`" — moved to
    // `every_route_that_names_a_base_is_inside_the_gated_sub_router`, beside
    // `base_addressing_routes`, when the adversarial review of 2026-09-12 found
    // that the claim it checked was weaker than the doc it was checking. It now
    // also asserts that every gated route is actually PROBED, which needs that
    // list in scope; and it was tied to a `.route_layer(` inside `pub fn
    // router(`, which is exactly the shape that had to change.
}

#[cfg(test)]
mod bypass_tests {
    use super::*;
    use crate::routes::session::diverge_tests::{
        install_test_user_action_key, TEST_USER_ACTION_KEY,
    };
    use crate::state::AppState;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use biorouter::conversation::message::Message;
    use biorouter::model::ModelConfig;
    use biorouter::session::SessionType;
    use serial_test::serial;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tower::ServiceExt;

    /// A string that appears in the seeded chat and nowhere else, so "the
    /// transcript came back" is an assertion rather than an impression.
    ///
    /// ⚠ **Unmistakably a fixture, and deliberately not shaped like a record.**
    /// These tests seed into the ONE session DB this binary shares —
    /// `AppState::new()` opens it — so a row that escapes [`SeededChat`]'s
    /// cleanup is read by every sibling test after it. `src/test_sandbox.rs`
    /// keeps that store off the developer's own sidebar, so a leak is no longer
    /// a privacy incident invented by the privacy feature's own suite — but a
    /// marker shaped like a patient identifier is still the wrong thing to write
    /// down, and a distinctive one is what a reader greps for when a row leaks.
    const MARKER_IN_THE_TRANSCRIPT: &str = "task58-transcript-marker-not-real-data";

    async fn get_session_with(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let app = crate::routes::session::routes(state);
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}"));
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn session_metadata_read_omits_history_without_weakening_private_reach() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Metadata-only synthetic fixture").await;
        let mut session = state
            .session_manager()
            .get_session(private.id(), false)
            .await
            .unwrap();
        session.extension_data.set_extension_state(
            "todo",
            "v1",
            serde_json::json!({
                "items": [{"id":"1", "text":"Inspect synthetic summary", "status":"pending"}]
            }),
        );
        state
            .session_manager()
            .update(private.id())
            .extension_data(session.extension_data)
            .apply()
            .await
            .unwrap();

        for query in ["", "?metadata_only=false", "?metadata_only=true"] {
            let path = format!("{}{query}", private.id());
            let (status, body) =
                get_session_with(state.clone(), &path, Some(TEST_USER_ACTION_KEY)).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                body.contains(MARKER_IN_THE_TRANSCRIPT),
                query != "?metadata_only=true"
            );
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["id"], private.id());
            assert_eq!(
                json["extension_data"]["todo.v1"]["items"][0]["text"],
                "Inspect synthetic summary"
            );
        }
        let path = format!("{}?metadata_only=true", private.id());
        let (status, body) = get_session_with(state.clone(), &path, None).await;
        let (missing_status, missing_body) =
            get_session_with(state.clone(), "29990101_99999?metadata_only=true", None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(status, missing_status);
        assert_eq!(body, missing_body);
        assert!(!body.contains("Inspect synthetic summary"));
        let (status, _) = get_session_with(
            state,
            &format!("{}?metadata_only=invalid", private.id()),
            Some(TEST_USER_ACTION_KEY),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// `GET /sessions/{id}/export` — the same transcript as
    /// [`get_session_with`], `to_string_pretty`'d.
    async fn get_export_with(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let app = crate::routes::session::routes(state);
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}/export"));
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `GET /sessions/{id}/events` — the same transcript as an opening SSE
    /// frame, then a live tail.
    ///
    /// ⚠ **The body must be read as a PREFIX, never with `to_bytes`.** An
    /// admitted observer's stream stays open for the life of the session, so
    /// draining it to completion hangs the test suite forever rather than
    /// failing it. This reads until the snapshot frame has arrived (or the whole
    /// finite body of a refusal has), then drops the stream — which is also what
    /// tears down the spawned observer task.
    async fn get_events_with(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        use futures::StreamExt;
        let app = crate::routes::session_events::routes(state);
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}/events"));
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let mut stream = res.into_body().into_data_stream();
        let mut collected: Vec<u8> = Vec::new();
        // The timeout is the backstop for the case this helper exists to avoid:
        // a stream that neither sends the snapshot nor ends. Its expiry is not
        // an assertion — whatever arrived is returned and the caller judges it.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while let Some(Ok(chunk)) = stream.next().await {
                collected.extend_from_slice(&chunk);
                if collected.len() >= 1_000_000
                    || String::from_utf8_lossy(&collected).contains("UpdateConversation")
                {
                    break;
                }
            }
        })
        .await;
        (status, String::from_utf8_lossy(&collected).into_owned())
    }

    /// `GET /diagnostics/{id}` — the support bundle, whose `session.json` is
    /// `SessionManager::export_session` verbatim.
    ///
    /// Returns the raw bytes because the payload is a **Deflated** zip: a
    /// `contains(MARKER)` over the compressed body would pass whether or not the
    /// transcript is in there, which is exactly the test that claims a guarantee
    /// it does not have. [`session_json_in`] decompresses instead.
    async fn get_diagnostics_with(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, Vec<u8>) {
        let proof = user_action.map(|key| ("X-User-Action", key));
        get_diagnostics_sending(state, session_id, proof).await
    }

    /// The same, sending one header of the caller's choosing.
    async fn get_diagnostics_sending(
        state: Arc<AppState>,
        session_id: &str,
        header: Option<(&str, &str)>,
    ) -> (StatusCode, Vec<u8>) {
        let app = crate::routes::status::routes(state);
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/diagnostics/{session_id}"));
        if let Some((name, value)) = header {
            builder = builder.header(name, value);
        }
        let res = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, bytes.to_vec())
    }

    /// `session.json` out of a diagnostics zip, decompressed.
    fn session_json_in(zip_bytes: &[u8]) -> String {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
            .expect("the diagnostics response is not a zip");
        let mut entry = archive
            .by_name("session.json")
            .expect("the diagnostics zip carries no session.json");
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        text
    }

    /// `POST /reply`.
    ///
    /// ⚠ The caller MUST already hold this session's turn lock. A `/reply` that
    /// gets past every check spawns a real agent turn against the developer's
    /// real configuration — which on this machine means real provider
    /// credentials in the Keychain. Holding the lock makes "the gate let it
    /// through" observable as a 409 from the turn lock, with nothing spawned and
    /// no streaming body to drain.
    async fn post_reply_with(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let app = crate::routes::reply::routes(state);
        let mut builder = Request::builder()
            .method("POST")
            .uri("/reply")
            .header("content-type", "application/json");
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let body = serde_json::json!({
            "session_id": session_id,
            "user_message": Message::user().with_text("summarise this chat"),
        });
        let res = app
            .oneshot(
                builder
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `POST /agent/update_working_dir`.
    ///
    /// ⚠ Like [`post_reply_with`], the caller MUST already hold this session's
    /// turn lock: the first thing this handler does after the gate is claim that
    /// lock, and a request that gets past both repoints a real chat at a
    /// directory and RESTARTS its agent there. Holding the lock makes "the gate
    /// let it through" observable as a 409, with nothing moved.
    async fn post_update_working_dir(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        post_json(
            crate::routes::agent::routes(state),
            "/agent/update_working_dir",
            serde_json::json!({
                "session_id": session_id,
                "working_dir": "/tmp/task58_session_reach",
            }),
            user_action,
        )
        .await
    }

    /// `POST /agent/add_extension`.
    ///
    /// The command names nothing that exists, so an accepted request has no MCP
    /// server to spawn — but it would still reach `get_agent`, which MINTS an
    /// agent from the developer's own configuration. That is why only the
    /// refusing arm of this route is driven, and it is refused before that call.
    async fn post_add_extension(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        post_json(
            crate::routes::agent::routes(state),
            "/agent/add_extension",
            serde_json::json!({
                "session_id": session_id,
                "config": {
                    "type": "stdio",
                    "name": "task58-probe",
                    "description": "",
                    "cmd": "/nonexistent/task58",
                    "args": [],
                    "timeout": null,
                },
            }),
            user_action,
        )
        .await
    }

    /// One JSON POST at `router`, with the proof-of-user header when supplied.
    async fn post_json(
        router: axum::Router,
        uri: &str,
        body: serde_json::Value,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json");
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = router
            .oneshot(
                builder
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn post_knowledge_active(
        state: Arc<AppState>,
        body: serde_json::Value,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let app = crate::routes::configure(state, "task-58-secret".to_string());
        let mut builder = Request::builder()
            .method("POST")
            .uri("/knowledge/active")
            .header("content-type", "application/json");
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = app
            .oneshot(
                builder
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn get_knowledge_active(
        state: Arc<AppState>,
        session_id: &str,
        user_action: Option<&str>,
    ) -> (StatusCode, String) {
        let app = crate::routes::configure(state, "task-58-secret".to_string());
        let encoded: String = url::form_urlencoded::byte_serialize(session_id.as_bytes()).collect();
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/knowledge/active?session_id={encoded}"));
        if let Some(key) = user_action {
            builder = builder.header("X-User-Action", key);
        }
        let res = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A chat seeded by this module, which deletes itself when the test's scope
    /// ends — **including on a panic**, which a `delete_session` at the end of
    /// the test body cannot do.
    ///
    /// ⚠ The store here is the ONE session DB this binary shares, so a row that
    /// outlives a failing assertion is one every later test reads, with no
    /// obvious provenance. `block_in_place` is what lets an async delete run
    /// from `Drop`, and it is only legal on a multi-threaded runtime — so
    /// `#[tokio::test(flavor = "multi_thread")]` on every test below is a
    /// requirement of this type, not a habit.
    struct SeededChat {
        state: Arc<AppState>,
        id: String,
    }

    impl SeededChat {
        fn id(&self) -> &str {
            &self.id
        }
    }

    impl Drop for SeededChat {
        fn drop(&mut self) {
            let state = self.state.clone();
            let id = std::mem::take(&mut self.id);
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async move {
                    // Reported, never panicked: on the unwind path a second panic
                    // aborts the process and takes the real failure's message with
                    // it, which would turn a legible assertion into a bare abort.
                    if let Err(e) = state.session_manager().delete_session(&id).await {
                        eprintln!("task 58: could not clean up the seeded chat {id}: {e}");
                    }
                })
            });
        }
    }

    /// One chat at `tier` with a marker message in it. A private one is raised
    /// the way a real one gets there — by binding a private provider — rather
    /// than by writing the column, so what these tests refuse is the same state
    /// a user's own chat reaches. The returned guard deletes it.
    async fn seed_chat(
        state: &Arc<AppState>,
        label: &str,
        tier: SessionClassification,
    ) -> SeededChat {
        let manager = state.session_manager();
        let session = manager
            .create_session(
                PathBuf::from("/tmp/task58_session_reach"),
                label.to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        manager
            .add_message(
                &session.id,
                &Message::user().with_text(MARKER_IN_THE_TRANSCRIPT),
            )
            .await
            .unwrap();
        if tier == SessionClassification::Private {
            manager
                .update(&session.id)
                .provider_name("versa_azure")
                .model_config(ModelConfig::new("gpt-4o").unwrap())
                .raise_privacy(SessionClassification::Private, "turn:versa_azure")
                .apply()
                .await
                .unwrap();
        }
        SeededChat {
            state: state.clone(),
            id: session.id,
        }
    }

    async fn seed_private_chat(state: &Arc<AppState>, label: &str) -> SeededChat {
        seed_chat(state, label, SessionClassification::Private).await
    }

    /// Issue #56 Task 58 / #47. **The bypass itself, as a named regression
    /// test.** This is the test that would have caught the hole, and it is the
    /// one that must never be deleted.
    ///
    /// Hold nothing but the daemon secret — which AR-11 measured the agent can
    /// recover — name a private session, and try the two things that dominate
    /// every other session-addressing route: read its transcript, and run a turn
    /// in it. A caller who can run a turn in a session can already do anything
    /// that session can do.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn holding_the_secret_you_cannot_read_a_private_transcript_or_run_a_turn_in_it() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 private (test fixture)").await;
        let private_id = private.id();

        // 1. READ. A caller holding only the daemon secret must not get the
        //    transcript.
        let (status, body) = get_session_with(state.clone(), private_id, None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret read a private transcript"
        );
        assert!(
            !body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the refusal carried the private conversation in its body"
        );

        // 2. …and the person at the keyboard still can.
        let (status, body) =
            get_session_with(state.clone(), private_id, Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user cannot read their own chat"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the user's own read did not return the conversation"
        );

        // 3. RUN A TURN. `/reply` dominates every other route on the list.
        //    The turn lock is held for the whole exchange so that a request the
        //    gate lets through stops at a 409 instead of spawning a real turn
        //    against real provider credentials.
        let turn_guard = state
            .try_begin_turn_idempotent(private_id, tokio_util::sync::CancellationToken::new(), None)
            .expect("no turn is running in a session created a moment ago");

        let (status, _) = post_reply_with(state.clone(), private_id, None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret ran an agent turn, with tools, in a \
             private chat"
        );

        let (status, _) =
            post_reply_with(state.clone(), private_id, Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "the user's own turn was refused; 409 here is the turn lock this test holds, \
             i.e. the request got past the barrier as it should"
        );

        drop(turn_guard);
    }

    /// Issue #56 Task 58, Step 4.1: **a public target is unaffected.**
    ///
    /// The half a gate written only for its refusal never drives, and the
    /// expensive one to get wrong. [`super::target_tier`] resolves a real row out
    /// of the real store, so if it ever mis-read a valid public session — a
    /// column renamed, a default that flips, a transient store error swallowed
    /// into `Unreadable` — then EVERY header-less caller would be refused on
    /// EVERY public chat, and every other assertion in this module would still
    /// pass. [`super::tests::a_public_target_is_reachable_by_every_caller`] pins
    /// the decision; this pins that a real public row on this machine arrives at
    /// that decision as `Public`.
    ///
    /// Each route is driven to a status only its own body can produce, so
    /// "not a 403" is nowhere the assertion:
    ///
    /// * `GET /sessions/{id}` returns the transcript, and the marker is in it;
    /// * `POST /reply` and `POST /agent/update_working_dir` each stop at the turn
    ///   lock this test holds — the first thing each does after the gate — so
    ///   their 409 is a status the gate cannot produce. Holding it is also what
    ///   keeps a request that got through from spawning a real turn against real
    ///   provider credentials, or repointing a chat and restarting its agent.
    ///
    /// ⚠ `POST /agent/add_extension` is deliberately NOT driven on this arm, and
    /// that is a cost of the route rather than an omission: passing its gate
    /// means `get_agent` mints a real agent from the developer's own
    /// configuration and the handler then attaches an extension to it. Its
    /// refusing arm is driven by
    /// [`the_other_two_gated_routes_refuse_a_private_chat_over_http`], and there
    /// is nothing between its gate and its handler that the other three do not
    /// also have — it is the same `session_reach(` call, with `Public` returning
    /// `Ok(())` unconditionally.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_public_chat_is_reachable_over_http_by_a_caller_that_proves_nothing() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let public = seed_chat(
            &state,
            "Task 58 public (test fixture)",
            SessionClassification::Public,
        )
        .await;

        // READ. The whole transcript, to a caller carrying nothing but the
        // daemon secret — which is exactly the request the gate must not touch.
        // All four spellings of that read, because a gate added to one of them
        // with the wrong sense would refuse every header-less client on every
        // public chat, and nothing else here would notice.
        let (status, body) = get_session_with(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the gate is a wall in front of the user: it refused a PUBLIC chat ({body})"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "a public read came back without the conversation: {body}"
        );

        let (status, body) = get_export_with(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "/sessions/{{id}}/export refused an unproven caller on a PUBLIC chat ({body})"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "a public export came back without the conversation: {body}"
        );

        let (status, body) = get_events_with(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "/sessions/{{id}}/events refused an unproven caller on a PUBLIC chat ({body})"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "a public observer opened without the conversation: {body}"
        );

        let (status, bytes) = get_diagnostics_with(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "/diagnostics/{{id}} refused an unproven caller on a PUBLIC chat"
        );
        assert!(
            session_json_in(&bytes).contains(MARKER_IN_THE_TRANSCRIPT),
            "a public diagnostics bundle came back without the conversation"
        );

        let turn_guard = state
            .try_begin_turn_idempotent(
                public.id(),
                tokio_util::sync::CancellationToken::new(),
                None,
            )
            .expect("no turn is running in a session created a moment ago");

        let (status, body) = post_reply_with(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "/reply refused an unproven caller on a PUBLIC chat; 409 here is the turn lock \
             this test holds, i.e. the request reached the handler as it should ({body})"
        );

        let (status, body) = post_update_working_dir(state.clone(), public.id(), None).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "/agent/update_working_dir refused an unproven caller on a PUBLIC chat; 409 here \
             is the turn lock this test holds ({body})"
        );

        drop(turn_guard);
    }

    /// The two routes on the gated list that
    /// [`holding_the_secret_you_cannot_read_a_private_transcript_or_run_a_turn_in_it`]
    /// does not drive, on their refusing arm, over HTTP.
    ///
    /// Neither is additional capability — `/reply` dominates both, and it is
    /// already covered. They are here because "the gate is on this route" is
    /// otherwise only [`super::tests::every_gated_route_resolves_the_tier_before_it_touches_the_session`],
    /// and a source scan cannot see a `session_reach(` call whose result was
    /// discarded.
    ///
    /// The refusal is asserted by its full text, not by its status, because these
    /// two return it through `ErrorResponse` — a JSON envelope — while
    /// `GET /sessions/{id}` returns it as plain text. One sentence has to survive
    /// both shapes, or a client cannot recognise the boundary it hit.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_other_two_gated_routes_refuse_a_private_chat_over_http() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 routes (test fixture)").await;

        // Held for the same reason as everywhere else here: if the gate ever
        // stopped firing, this request would repoint a real chat and restart its
        // agent rather than merely returning the wrong status.
        let turn_guard = state
            .try_begin_turn_idempotent(
                private.id(),
                tokio_util::sync::CancellationToken::new(),
                None,
            )
            .expect("no turn is running in a session created a moment ago");

        let (status, body) = post_update_working_dir(state.clone(), private.id(), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret repointed a private chat at a directory \
             of its choosing and restarted its agent there ({body})"
        );
        assert!(
            body.contains(SESSION_OUT_OF_REACH),
            "the refusal did not survive the JSON envelope: {body}"
        );

        drop(turn_guard);

        let (status, body) = post_add_extension(state.clone(), private.id(), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret attached tools to a private chat ({body})"
        );
        assert!(
            body.contains(SESSION_OUT_OF_REACH),
            "the refusal did not survive the JSON envelope: {body}"
        );
    }

    /// `GET /sessions/{id}/export` — the same transcript as
    /// [`holding_the_secret_you_cannot_read_a_private_transcript_or_run_a_turn_in_it`]
    /// reads, `to_string_pretty`'d and reachable from the generated TS client as
    /// `exportSession`.
    ///
    /// ⚠ **This route's gate shipped with no test of any kind** — it was on
    /// neither the ordering scan next door nor this module's HTTP list — so
    /// deleting the two lines in `export_session` turned nothing red. That is
    /// the same shape as the hole the gate closes, one level up.
    ///
    /// ⚠ **Both arms.** A refusal-only test passes equally well against a route
    /// that 403s everything, so the proving arm asserts the marker really comes
    /// back — which is what makes the refusing arm a refusal *of the transcript*
    /// rather than of the route.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_export_sibling_refuses_a_private_transcript_over_http() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 export (test fixture)").await;

        let (status, body) = get_export_with(state.clone(), private.id(), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret exported a private transcript"
        );
        assert!(
            !body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the refusal carried the private conversation in its body: {body}"
        );

        let (status, body) =
            get_export_with(state.clone(), private.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user cannot export their own chat: {body}"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the user's own export did not return the conversation: {body}"
        );
    }

    /// `GET /sessions/{id}/events` — the same transcript as an opening
    /// `UpdateConversation` frame, and then a live tail of everything said next.
    ///
    /// ⚠ **The one partial pin this route had was not about privacy.**
    /// `session_events::tests::observing_an_unknown_session_is_refused` asserts
    /// 403 for an id that does not exist, which the gate happens to produce via
    /// `Unreadable` — so deleting the gate does turn that test red, but it says
    /// nothing about a private chat's transcript, which is the property the gate
    /// exists for. A future reader "restoring" the honest 404 there would reopen
    /// this hole and see a green suite.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_events_stream_refuses_a_private_transcript_over_http() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 events (test fixture)").await;

        let (status, body) = get_events_with(state.clone(), private.id(), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret opened a live observer on a private \
             chat and was handed its whole conversation as the first frame"
        );
        assert!(
            !body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the refusal carried the private conversation in its body: {body}"
        );

        let (status, body) =
            get_events_with(state.clone(), private.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user cannot watch their own chat: {body}"
        );
        assert!(
            body.contains(MARKER_IN_THE_TRANSCRIPT),
            "the user's own observer opened without the conversation: {body}"
        );
    }

    /// `GET /diagnostics/{id}` — the support bundle, whose `session.json` is
    /// `SessionManager::export_session` verbatim and whose `logs/` entries carry
    /// this session's prompts.
    ///
    /// ⚠ **The marker is asserted through the DECOMPRESSOR.** The zip is
    /// Deflated, so `contains(MARKER)` over the response bytes answers "no"
    /// whether or not the transcript is in there — a test written that way would
    /// pass with the gate deleted, which is worse than no test at all.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_diagnostics_bundle_refuses_a_private_transcript_over_http() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 diagnostics (test fixture)").await;

        let (status, bytes) = get_diagnostics_with(state.clone(), private.id(), None).await;
        let refusal = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret downloaded a private chat's transcript \
             as a diagnostics zip"
        );
        assert!(
            !refusal.starts_with("PK"),
            "the refusal is a zip, so the bundle was generated and returned anyway"
        );
        assert!(
            !refusal.contains(MARKER_IN_THE_TRANSCRIPT),
            "the refusal carried the private conversation in its body: {refusal}"
        );

        let (status, bytes) =
            get_diagnostics_with(state.clone(), private.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user cannot download diagnostics for their own chat"
        );
        assert!(
            session_json_in(&bytes).contains(MARKER_IN_THE_TRANSCRIPT),
            "the user's own bundle came back without the conversation, so the refusal above \
             is not evidence that the gate withholds a transcript"
        );
    }

    /// A caller that states a private model reads a private chat through the other routes, and a
    /// bundle is a file, for which `biorouter session diagnostics` also asks the computer's
    /// sign-in. Without the person's proof this route has nobody to ask, so the bundle comes
    /// without the chat and says how to get one with it. A public chat still comes whole.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_stated_private_model_gets_a_bundle_without_the_private_chat() {
        use std::io::Read;

        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Diagnostics without a person (fixture)").await;
        let public = seed_chat(
            &state,
            "Diagnostics of a public chat (fixture)",
            SessionClassification::Public,
        )
        .await;

        let stated = Some((CALLER_PROVIDER_HEADER, "versa_azure"));
        let (status, bytes) = get_diagnostics_sending(state.clone(), private.id(), stated).await;
        assert_eq!(status, StatusCode::OK);
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut notes = String::new();
        for at in 0..archive.len() {
            let mut file = archive.by_index(at).unwrap();
            let mut contents = Vec::new();
            file.read_to_end(&mut contents).unwrap();
            let contents = String::from_utf8_lossy(&contents).into_owned();
            assert_ne!(file.name(), "session.json");
            assert!(
                !contents.contains(MARKER_IN_THE_TRANSCRIPT),
                "{} holds what the chat said",
                file.name()
            );
            if file.name() == "collection-notes.txt" {
                notes = contents;
            }
        }
        assert!(
            notes.contains("The chat was left out because it is private"),
            "{notes}"
        );
        assert!(
            notes.contains(&format!(
                "`biorouter session diagnostics --session-id {}`",
                private.id()
            )),
            "{notes}"
        );

        let (status, bytes) = get_diagnostics_sending(state.clone(), public.id(), stated).await;
        assert_eq!(status, StatusCode::OK);
        assert!(session_json_in(&bytes).contains(MARKER_IN_THE_TRANSCRIPT));
    }

    /// Issue #56 Task 58, Step 4.3, over HTTP: the refusal is not an oracle.
    ///
    /// [`super::tests::no_such_session_and_a_private_session_are_the_same_refusal`]
    /// pins the decision; this pins that the ROUTE does not add a distinguisher
    /// of its own on the way out — a different status, a different body, a
    /// validation answer that only a real id could produce.
    ///
    /// And the other direction, which is the part that keeps this from being
    /// satisfied by a route that refuses everything: a caller who DOES prove it
    /// is the user is told the truth, 200 for the one that exists and 404 for
    /// the one that does not.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn an_unproven_caller_cannot_tell_a_private_chat_from_one_that_does_not_exist() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let chat = seed_private_chat(&state, "Task 58 oracle (test fixture)").await;
        // Syntactically valid (so `is_valid_session_id` cannot answer for the
        // store) and not a session on this machine.
        let absent_id = "task58-no-such-session-0000";

        let private = get_session_with(state.clone(), chat.id(), None).await;
        let absent = get_session_with(state.clone(), absent_id, None).await;
        assert_eq!(
            private, absent,
            "an unproven caller can tell a private chat from one that does not exist"
        );
        assert_eq!(private.0, StatusCode::FORBIDDEN);

        // The user is told the difference, which is what makes the equality
        // above a property of the *refusal* rather than of a route that answers
        // 403 to everything.
        let (status, _) =
            get_session_with(state.clone(), chat.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) =
            get_session_with(state.clone(), absent_id, Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the person at the keyboard is entitled to know the chat is not there"
        );
    }

    /// The knowledge gate is a middleware, and a middleware that is layered onto
    /// the wrong router — or matched against the wrong spelling of the path,
    /// which is exactly what `nest` makes ambiguous — is a security control that
    /// silently does nothing. So it is exercised through the REAL router tree
    /// (`routes::configure`), not through a hand-built one.
    ///
    /// ⚠ **Every request here must be one the handler REJECTS, and that is a
    /// constraint of the route rather than a style.** `set_active` writes into
    /// the developer's real knowledge directory — a selection this test invented,
    /// silently replacing a list the person at this machine curated. An earlier
    /// version of this test sent `{"hidden_kbs": []}` at machine scope and did
    /// exactly that: `~/.config/biorouter/knowledge/.hidden-kbs` was rewritten to
    /// `[]` on every run, so anyone who had hidden a base and then ran the server
    /// suite silently got it back.
    ///
    /// So the two pass-through arms name a primary that does not exist.
    /// `apply_selection_unlocked` decides everything before it commits anything,
    /// and an unknown primary fails in the decide half — which makes the 400 a
    /// stronger signal than the old `assert_ne!(403)` as well as a harmless one:
    /// only `set_selection` echoes the kb id back, so nothing but the real
    /// handler could have produced this body.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_knowledge_active_gate_is_actually_wired() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Task 58 knowledge (test fixture)").await;
        let public = seed_chat(
            &state,
            "Task 58 knowledge public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        // A base id that exists on no machine, so the handler refuses to pin it
        // and returns before its commit half.
        const NO_SUCH_KB: &str = "task58-no-such-kb";

        let (status, body) = post_knowledge_active(
            state.clone(),
            serde_json::json!({ "session_id": private.id(), "hidden_kbs": [] }),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a caller holding only the daemon secret repointed a private chat's knowledge \
             bases: {body}"
        );

        let (status, body) = get_knowledge_active(state.clone(), private.id(), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "an unproven caller read a private chat's knowledge selection: {body}"
        );
        let (status, body) =
            get_knowledge_active(state.clone(), private.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user-action proof should reach the private selection: {body}"
        );

        // Step 4.1's other half, for this route: a PUBLIC chat is untouched by
        // the layer and reaches the handler, which answers on its own terms.
        //
        // ⚠ Since QA's 2026-09-10 sweep the handler's own terms, for an
        // unproven caller naming a base that does not exist, are the
        // KNOWLEDGE-BASE refusal — the one it gives for a private base, so that
        // pinning is not a way to ask which ids exist. That body is still one
        // only the handler can produce (the layer's is `SESSION_OUT_OF_REACH`),
        // so it proves the layer let the request through as well as the old
        // 400 did. The person at the keyboard still gets the 400 that names
        // the id, from `set_selection`.
        for session in [Some(public.id()), None] {
            let mut body = serde_json::json!({ "primary_kb": NO_SUCH_KB });
            if let Some(id) = session {
                body["session_id"] = serde_json::json!(id);
            }
            let (status, answer) = post_knowledge_active(state.clone(), body.clone(), None).await;
            assert_eq!(
                (status, answer.as_str()),
                (StatusCode::FORBIDDEN, KNOWLEDGE_BASE_OUT_OF_REACH),
                "{session:?}: the layer refused an unproven caller the session gate should have \
                 let through, or the handler told it whether the base exists"
            );
            let (status, answer) =
                post_knowledge_active(state.clone(), body, Some(TEST_USER_ACTION_KEY)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{session:?}: {answer}");
            assert!(
                answer.contains(NO_SUCH_KB),
                "this 400 did not come from `set_selection`: only it echoes the kb id: {answer}"
            );
        }
    }

    // ─── QA 2026-09-10 (H2 / M1 / M2 / F0): the rest of the chat surface ───
    //
    // Every test below drives the REAL router tree with the headers each
    // caller really sends. "Secret only" is the caller QA measured: a public
    // chat's shell that recovered the daemon secret with `ps eww`. The daemon
    // cannot tell it from any other client, so it is a public model.

    /// The proof-of-user header, exactly as the desktop app sends it.
    const PROOF: (&str, &str) = ("X-User-Action", TEST_USER_ACTION_KEY);

    /// A caller stating that it runs under an institution-hosted model — the
    /// CLI's shape, and the capability half of the gate.
    const PRIVATE_CAPABILITY: (&str, &str) = (CALLER_PROVIDER_HEADER, "versa_azure");

    /// One request through `routes::configure`, the tree `commands::agent`
    /// serves, so a gate wired onto the wrong router is measured rather than
    /// assumed. `check_token` is layered outside `configure`, so every request
    /// here already holds the daemon secret — which is the whole premise.
    async fn call(
        state: Arc<AppState>,
        method: &str,
        uri: &str,
        body: Option<serde_json::Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, String) {
        let app = crate::routes::configure(state, "qa-h2-f0-sweep-secret".to_string());
        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let body = match body {
            Some(json) => {
                builder = builder.header("content-type", "application/json");
                Body::from(serde_json::to_vec(&json).unwrap())
            }
            None => Body::empty(),
        };
        let res = app.oneshot(builder.body(body).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Every route that names ONE chat and answered a secret-only caller when
    /// QA measured it, as `(method, uri, body)` for a given id.
    ///
    /// ⚠ **Destructive last.** Before this change the first row deleted the
    /// chat outright, which would turn every later row into a probe of an
    /// absent id and hide what each of them did to a real one.
    fn chat_addressing_routes(id: &str) -> Vec<(&'static str, String, Option<serde_json::Value>)> {
        vec![
            ("GET", format!("/sessions/{id}/extensions"), None),
            ("GET", format!("/sessions/{id}/usage"), None),
            ("GET", format!("/sessions/{id}/usage-limit"), None),
            ("GET", format!("/sessions/{id}/compaction"), None),
            ("GET", format!("/sessions/{id}/subagents"), None),
            // Decision models: the log holds what was sent, and the settings
            // choose which model reads the chat. `routes::decisions`' own tests
            // drive these and the two routes that name a chat in a query or a
            // body.
            ("GET", format!("/sessions/{id}/decisions"), None),
            ("GET", format!("/sessions/{id}/decisions/summary"), None),
            ("GET", format!("/sessions/{id}/decision-settings"), None),
            ("GET", format!("/sessions/{id}/decision-chat"), None),
            ("GET", format!("/agent/tools?session_id={id}"), None),
            (
                "GET",
                format!("/agent/callable_tool_count?session_id={id}"),
                None,
            ),
            (
                "POST",
                "/workflows/create".to_string(),
                Some(serde_json::json!({ "session_id": id })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/name"),
                Some(serde_json::json!({ "name": "renamed by an unproven caller" })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/user_workflow_values"),
                Some(serde_json::json!({ "userWorkflowValues": {} })),
            ),
            (
                "POST",
                "/skills/session".to_string(),
                Some(serde_json::json!({ "sessionId": id, "add": ["qa-h2-probe-skill"] })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/usage-limit"),
                Some(serde_json::json!({ "mode": "unlimited" })),
            ),
            (
                "POST",
                format!("/sessions/{id}/figures/fig-7k2m9q/look"),
                Some(serde_json::json!({ "quick": ["larger"] })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/compaction"),
                Some(serde_json::json!({ "threshold": 0.6 })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/decision-settings"),
                Some(serde_json::json!({ "monitors": [] })),
            ),
            (
                "PUT",
                format!("/sessions/{id}/decision-chat"),
                Some(serde_json::json!({
                    "question": { "instructions": "Is it done?", "kind": { "binary": {} } }
                })),
            ),
            // The person's phase-gate controls: what may hold the chat's
            // delegated work. The removal last of the three.
            (
                "PUT",
                format!("/sessions/{id}/phase-gates/research"),
                Some(serde_json::json!({ "questions": { "done": "Is it done?" } })),
            ),
            (
                "POST",
                format!("/sessions/{id}/phase-gates/research/decision"),
                Some(serde_json::json!({ "decision": "pass" })),
            ),
            (
                "DELETE",
                format!("/sessions/{id}/phase-gates/research"),
                None,
            ),
            (
                "POST",
                format!("/sessions/{id}/edit_message"),
                Some(serde_json::json!({ "timestamp": 0, "editType": "edit" })),
            ),
            ("DELETE", format!("/sessions/{id}"), None),
        ]
    }

    /// **F0, and the sweep it asked for.** QA held nothing but the daemon
    /// secret and was refused a private chat's transcript — then deleted the
    /// same chat, four of four. Every route that names a chat now asks the
    /// read's own gate, so each one answers an unproven caller exactly as
    /// `GET /sessions/{id}` does: the same status, the same bytes, and the same
    /// answer for a chat that does not exist.
    ///
    /// Mismatches are collected rather than asserted one at a time, so a
    /// regression reports every door it reopened instead of the first.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn every_route_that_names_a_private_chat_refuses_it_exactly_as_the_read_does() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "QA F0 sweep (test fixture)").await;
        // Syntactically a session id, and not a row on this machine.
        let absent = "29990101_424242";

        let before = state
            .session_manager()
            .get_session(private.id(), true)
            .await
            .unwrap();

        let (read_status, read_body) = get_session_with(state.clone(), private.id(), None).await;
        assert_eq!(read_status, StatusCode::FORBIDDEN);
        assert_eq!(
            read_body, SESSION_OUT_OF_REACH,
            "the read path's refusal is what every route below is compared against"
        );

        let mut leaks = Vec::new();
        for target in [private.id(), absent] {
            for (method, uri, body) in chat_addressing_routes(target) {
                let (status, got) = call(state.clone(), method, &uri, body, &[]).await;
                if status != read_status || got != read_body {
                    leaks.push(format!("{method} {uri} -> {status}: {got:.160}"));
                }
            }
        }
        assert!(
            leaks.is_empty(),
            "a caller holding nothing but the daemon secret was answered differently from \
             `GET /sessions/{{id}}` by {} route(s):\n  {}",
            leaks.len(),
            leaks.join("\n  ")
        );

        // …and nothing moved: the chat is still there, under its own name, with
        // its transcript and its extension state.
        let after = state
            .session_manager()
            .get_session(private.id(), true)
            .await
            .expect("an unproven caller removed a private chat");
        assert_eq!(
            after.name, before.name,
            "an unproven caller renamed a private chat"
        );
        assert_eq!(
            serde_json::to_value(&after.conversation).unwrap(),
            serde_json::to_value(&before.conversation).unwrap(),
            "an unproven caller changed a private chat's transcript"
        );
        assert_eq!(
            serde_json::to_value(&after.extension_data).unwrap(),
            serde_json::to_value(&before.extension_data).unwrap(),
            "an unproven caller wrote into a private chat's per-chat state"
        );
    }

    /// The other half, which "refuse the unproven caller" alone would satisfy
    /// by refusing everyone: the person at the keyboard (the proof) and a
    /// program running under a private model (the capability) both still get
    /// through. Each route is driven to a status only its own body can produce,
    /// chosen so nothing expensive or irreversible runs: the turn lock (409), a
    /// queued child (424), a chat with no workflow (404) or no transcript (an
    /// `error` field).
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_person_at_the_keyboard_and_a_private_caller_still_reach_each_one() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();

        for credential in [PROOF, PRIVATE_CAPABILITY] {
            let private = seed_private_chat(&state, "QA F0 admitted arm (test fixture)").await;
            let id = private.id();
            let headers = [credential];

            let (status, body) = call(
                state.clone(),
                "GET",
                &format!("/sessions/{id}/extensions"),
                None,
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{credential:?} extensions: {body}");
            let (status, body) = call(
                state.clone(),
                "GET",
                &format!("/sessions/{id}/usage"),
                None,
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{credential:?} usage: {body}");

            let (status, body) = call(
                state.clone(),
                "PUT",
                &format!("/sessions/{id}/name"),
                Some(serde_json::json!({ "name": "renamed by the user" })),
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{credential:?} rename: {body}");

            // No workflow was ever attached, so the handler's own 404 is the
            // proof it ran.
            let (status, body) = call(
                state.clone(),
                "PUT",
                &format!("/sessions/{id}/user_workflow_values"),
                Some(serde_json::json!({ "userWorkflowValues": {} })),
                &headers,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{credential:?} workflow values: {body}"
            );

            let (status, body) = call(
                state.clone(),
                "POST",
                "/skills/session",
                Some(serde_json::json!({ "sessionId": id, "add": ["qa-h2-probe-skill"] })),
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{credential:?} skills: {body}");

            // Held so an admitted in-place edit stops at the lock instead of
            // truncating the chat.
            let turn_guard = state
                .try_begin_turn_idempotent(id, tokio_util::sync::CancellationToken::new(), None)
                .expect("no turn is running in a session created a moment ago");
            let (status, body) = call(
                state.clone(),
                "POST",
                &format!("/sessions/{id}/edit_message"),
                Some(serde_json::json!({ "timestamp": 0, "editType": "edit" })),
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{credential:?} edit: {body}");
            drop(turn_guard);

            // DELETE last: admitted, it removes the row, which is the point.
            let (status, body) = call(
                state.clone(),
                "DELETE",
                &format!("/sessions/{id}"),
                None,
                &headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{credential:?} delete: {body}");
            assert!(
                state
                    .session_manager()
                    .get_session(id, false)
                    .await
                    .is_err(),
                "an admitted delete left the row behind"
            );
        }

        // `/workflows/create` on a chat whose provider cannot be built here
        // (no credentials in the sandbox) answers with a 200 whose `error`
        // field is the handler's own — measured before this change as
        // "Failed to create workflow: Provider not set". Nothing reaches a
        // model, and the gate cannot produce that body.
        let empty = seed_private_chat_without_messages(&state, "QA F0 empty (test fixture)").await;
        let (status, body) = call(
            state.clone(),
            "POST",
            "/workflows/create",
            Some(serde_json::json!({ "session_id": empty.id() })),
            &[PROOF],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "workflows/create: {body}");
        let answer: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            answer["error"].is_string() && !body.contains(SESSION_OUT_OF_REACH),
            "workflows/create did not reach its own handler: {body}"
        );
        // The admitted request built an agent for the chat. Dropped here: this
        // database recycles `YYYYMMDD_N` ids once a row is deleted, and a
        // cached agent left under this id would be found by the next test's
        // fresh chat and read as something that test's request created.
        let _ = state.agent_manager.remove_session(empty.id()).await;

        // The two tool routes, on a QUEUED child: admitted, each reaches the
        // not-ready answer (424) rather than minting an agent for the chat.
        let child = seed_queued_private_child(&state).await;
        for uri in [
            format!("/agent/tools?session_id={}", child.chat.id()),
            format!("/agent/callable_tool_count?session_id={}", child.chat.id()),
        ] {
            let (status, body) = call(state.clone(), "GET", &uri, None, &[PROOF]).await;
            assert_eq!(status, StatusCode::FAILED_DEPENDENCY, "{uri}: {body}");
        }
    }

    /// **M2, as QA measured it.** `GET /agent/tools?session_id=<private>`
    /// handed a secret-only caller the private chat's tool names while
    /// `add_extension` on the same chat refused. Asserted on the queued-child
    /// shape so the admitted arm is observable without an agent being built.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_private_chats_tool_surface_is_refused_as_its_transcript_is() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let child = seed_queued_private_child(&state).await;
        // Measure THIS request: an agent cached under a recycled id by an
        // earlier test is not one this request created.
        let _ = state.agent_manager.remove_session(child.chat.id()).await;
        assert!(state.peek_agent(child.chat.id()).await.is_none());
        for uri in [
            format!("/agent/tools?session_id={}", child.chat.id()),
            format!("/agent/callable_tool_count?session_id={}", child.chat.id()),
        ] {
            let (status, body) = call(state.clone(), "GET", &uri, None, &[]).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::FORBIDDEN, SESSION_OUT_OF_REACH),
                "{uri} answered a secret-only caller"
            );
        }
        assert!(
            state.peek_agent(child.chat.id()).await.is_none(),
            "a refused caller still materialised an agent for the chat"
        );
    }

    /// A public chat is untouched on every one of these routes, for a caller
    /// that proves nothing — the gate is a condition on the target, never a
    /// wall in front of the client.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_public_chat_is_untouched_by_the_sweep() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let public = seed_chat(
            &state,
            "QA F0 public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let id = public.id();
        for (method, uri, expected) in [
            ("GET", format!("/sessions/{id}/extensions"), StatusCode::OK),
            ("GET", format!("/sessions/{id}/usage"), StatusCode::OK),
            ("GET", format!("/sessions/{id}/usage-limit"), StatusCode::OK),
            ("GET", format!("/sessions/{id}/compaction"), StatusCode::OK),
            ("DELETE", format!("/sessions/{id}"), StatusCode::OK),
        ] {
            let (status, body) = call(state.clone(), method, &uri, None, &[]).await;
            assert_eq!(status, expected, "{method} {uri}: {body}");
        }
    }

    /// **M1.** `GET /sessions` returned every row — 5,543 of them, 792 private,
    /// each with its title, directory and privacy reason — to a caller the
    /// singular read refuses. A listing now shows a caller exactly the rows the
    /// singular gate would admit it to, so it cannot learn from the list what
    /// per-id probing is worded not to tell it.
    ///
    /// Answered here is `session_reach.rs`'s open question: **filter, not
    /// refuse.** A refused list would break every client for the public chats
    /// the gate is deliberately inert on.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn every_listing_shows_a_caller_only_the_chats_it_could_open() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "QA M1 private (test fixture)").await;
        let public = seed_chat(
            &state,
            "QA M1 public (test fixture)",
            SessionClassification::Public,
        )
        .await;

        for (headers, sees_private) in [
            (&[][..], false),
            (&[PROOF][..], true),
            (&[PRIVATE_CAPABILITY][..], true),
        ] {
            for uri in ["/sessions", "/sessions?include_subagents=true"] {
                let (status, body) = call(state.clone(), "GET", uri, None, headers).await;
                assert_eq!(status, StatusCode::OK, "{uri}: {body}");
                assert!(
                    body.contains(public.id()),
                    "{uri} {headers:?} lost a public chat"
                );
                assert_eq!(
                    body.contains(private.id()),
                    sees_private,
                    "{uri} {headers:?}: private chat listed = {}",
                    body.contains(private.id())
                );
                if !sees_private {
                    assert!(
                        !body.contains("QA M1 private"),
                        "{uri} leaked the private chat's title without its id"
                    );
                }
            }
            let ids = sidebar_ids(&state, 50, headers).await;
            assert!(ids.contains(&public.id().to_string()));
            assert_eq!(ids.contains(&private.id().to_string()), sees_private);
        }
    }

    /// One `GET /sessions/changes` poll: the body, its revision, the chats it
    /// names as changed, and how long it took to answer.
    async fn poll_row_changes(
        state: Arc<AppState>,
        since: u64,
        ids: &[&str],
        timeout_ms: u64,
        headers: &[(&str, &str)],
    ) -> (String, u64, Vec<String>, std::time::Duration) {
        let started = std::time::Instant::now();
        let uri = format!(
            "/sessions/changes?since={since}&ids={}&timeout_ms={timeout_ms}",
            ids.join(",")
        );
        let (status, body) = call(state, "GET", &uri, None, headers).await;
        let elapsed = started.elapsed();
        assert_eq!(status, StatusCode::OK, "{headers:?}: {body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let revision = json["revision"].as_u64().expect("a revision");
        let changed = json["changes"]
            .as_array()
            .expect("changes is an array")
            .iter()
            .map(|change| change["session_id"].as_str().unwrap().to_string())
            .collect();
        (body, revision, changed, elapsed)
    }

    /// Rewrite a chat's binding the way another process does —
    /// `biorouter session --resume <id> --provider …` writes the row directly —
    /// so the feed has something to find.
    async fn rebind_row(state: &Arc<AppState>, id: &str, provider: &str, model: &str) {
        state
            .session_manager()
            .update(id)
            .provider_name(provider)
            .model_config(ModelConfig::new(model).unwrap())
            .apply()
            .await
            .unwrap();
    }

    /// `GET /sessions/changes` handed a caller holding only the daemon secret
    /// the provider, model and privacy tier of any chat it named — and every
    /// time one of them was switched. Measured on `main` (1038a113) against a
    /// sandboxed daemon: after another process switched a private chat's model,
    /// a secret-only poll naming that chat answered
    /// `{"session_id":…,"provider_name":"versa_azure","model_name":…,"privacy_tier":"private"}`
    /// while `GET /sessions/{that id}` refused the same caller.
    ///
    /// ⚠ **Three phases, because the content filter alone is the cheap half.**
    /// A poll that dropped the private change but still ANSWERED when it
    /// happened would let a caller name a private chat and time its model
    /// switches, which is the oracle `GET /sessions/running` was closed for.
    /// So phase 3 requires a poll naming a private chat to be byte-identical to
    /// one naming a chat that does not exist, and to wait out its timeout; and
    /// phase 4 requires a change someone ELSE surfaced not to wake it either.
    /// Phase 2 keeps the public chat in view throughout, because a route that
    /// answered every unproven caller `[]` would pass the rest while breaking
    /// the feed for every public chat.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_row_change_feed_reports_a_chat_only_to_a_caller_that_could_open_it() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Row feed private (test fixture)").await;
        let public = seed_chat(
            &state,
            "Row feed public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let both = [private.id(), public.id()];
        let absent = "29990101_424243";

        // PHASE 1 — the person's poll adopts both rows, silently.
        let (_, base, _, _) = poll_row_changes(state.clone(), 0, &both, 50, &[PROOF]).await;
        let (_, base, _, _) = poll_row_changes(state.clone(), base, &both, 50, &[PROOF]).await;

        // PHASE 2 — both chats are rebound by another writer.
        rebind_row(&state, private.id(), "versa_azure", "gpt-4o-mini").await;
        rebind_row(&state, public.id(), "anthropic", "claude-row-feed-probe").await;

        let (body, _, changed, _) = poll_row_changes(state.clone(), base, &both, 3000, &[]).await;
        assert!(
            changed.contains(&public.id().to_string()),
            "a secret-only caller lost a PUBLIC chat's change: {body}"
        );
        assert!(
            !body.contains(private.id()),
            "a secret-only caller was handed a PRIVATE chat's provider, model and tier: {body}"
        );
        for (headers, who) in [
            (&[PROOF][..], "the person at the keyboard"),
            (&[PRIVATE_CAPABILITY][..], "a program on a private model"),
        ] {
            let (body, _, changed, _) =
                poll_row_changes(state.clone(), base, &both, 3000, headers).await;
            assert!(
                changed.contains(&private.id().to_string())
                    && changed.contains(&public.id().to_string()),
                "{who} lost a change: {body}"
            );
            assert!(body.contains("\"privacy_tier\":\"private\""), "{body}");
        }
        // The private change now sits in the ring, surfaced by the person's
        // poll — and is still withheld from the secret-only caller.
        let (body, current, changed, _) =
            poll_row_changes(state.clone(), base, &both, 3000, &[]).await;
        assert!(changed.contains(&public.id().to_string()), "{body}");
        assert!(!body.contains(private.id()), "{body}");

        // PHASE 3 — the oracle. The private chat moves again, and a secret-only
        // poll naming ONLY it is indistinguishable from one naming no chat.
        //
        // ⚠ The poll naming no chat goes FIRST. Asked second, it would read the
        // global revision AFTER the private poll had moved it — so a private
        // poll that observed (and so published) the change it then withheld
        // would answer with the same revision as the control, and the equality
        // below would pass on the very leak it exists to catch. Measured: with
        // the observed-row filter removed, that order stayed green.
        let (named_absent, _, _, _) =
            poll_row_changes(state.clone(), current, &[absent], 1200, &[]).await;
        rebind_row(&state, private.id(), "versa_azure", "gpt-4o").await;
        let (named_private, _, _, waited) =
            poll_row_changes(state.clone(), current, &[private.id()], 1200, &[]).await;
        assert_eq!(
            named_private, named_absent,
            "naming a private chat whose row just moved answered differently from naming a chat \
             that does not exist"
        );
        assert!(
            waited >= std::time::Duration::from_millis(1000),
            "the poll naming a private chat answered early ({waited:?}), which times its switches"
        );

        // PHASE 4 — someone else's poll surfaces a private change while a
        // secret-only poll is parked on the public chat. It must not wake.
        let parked = {
            let state = state.clone();
            let public_id = public.id().to_string();
            tokio::spawn(async move {
                poll_row_changes(state, current, &[public_id.as_str()], 2500, &[]).await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        rebind_row(&state, private.id(), "versa_azure", "gpt-4.1").await;
        let (surfaced, _, changed, _) =
            poll_row_changes(state.clone(), current, &[private.id()], 3000, &[PROOF]).await;
        assert!(
            changed.contains(&private.id().to_string()),
            "the person's poll did not surface the change this phase needs: {surfaced}"
        );
        let (body, _, _, waited) = parked.await.unwrap();
        assert!(!body.contains(private.id()), "{body}");
        assert!(
            waited >= std::time::Duration::from_millis(2000),
            "a private chat's change woke a secret-only poll after {waited:?}: {body}"
        );

        // PHASE 5 — a change recorded while its chat was PUBLIC, read after the
        // chat went private. The ring keeps a change stamped with the tier the
        // row had THEN, and filtering on that stamp alone kept handing it to a
        // secret-only caller — naming the chat or a missing id alike — while
        // `GET /sessions/{id}` refused the same caller (independent QA,
        // 2026-09-14, on this branch).
        let went_private = seed_chat(
            &state,
            "Row feed went private (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let gone = seed_chat(
            &state,
            "Row feed deleted (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let pair = [went_private.id(), gone.id()];
        let (_, before, _, _) = poll_row_changes(state.clone(), 0, &pair, 50, &[PROOF]).await;
        let (_, before, _, _) = poll_row_changes(state.clone(), before, &pair, 50, &[PROOF]).await;
        rebind_row(
            &state,
            went_private.id(),
            "anthropic",
            "claude-went-private",
        )
        .await;
        rebind_row(&state, gone.id(), "anthropic", "claude-then-deleted").await;
        let (body, _, changed, _) = poll_row_changes(state.clone(), before, &pair, 3000, &[]).await;
        assert!(
            changed.contains(&went_private.id().to_string())
                && changed.contains(&gone.id().to_string()),
            "precondition: both changes were recorded while their chats were public and are \
             reported to a secret-only caller: {body}"
        );

        state
            .session_manager()
            .update(went_private.id())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
        state
            .session_manager()
            .delete_session(gone.id())
            .await
            .unwrap();
        for ids in [&[went_private.id()][..], &[gone.id()][..], &[absent][..]] {
            let (body, _, _, _) = poll_row_changes(state.clone(), before, ids, 1200, &[]).await;
            assert!(
                !body.contains(went_private.id()),
                "naming {ids:?}, a secret-only caller was handed the earlier binding of a chat \
                 that is private now: {body}"
            );
            assert!(
                !body.contains(gone.id()),
                "naming {ids:?}, a secret-only caller was handed the binding of a chat that no \
                 longer exists: {body}"
            );
        }
        // The person still reads the chat that went private, and every change
        // it made on the way.
        let (body, _, changed, _) =
            poll_row_changes(state.clone(), before, &[went_private.id()], 3000, &[PROOF]).await;
        assert!(
            changed.contains(&went_private.id().to_string()),
            "the person lost the change of a chat that went private: {body}"
        );
    }

    /// Pull the id set out of a `GET /sessions/running` body.
    async fn running_ids(state: Arc<AppState>, headers: &[(&str, &str)]) -> (String, Vec<String>) {
        let (status, body) = call(state, "GET", "/sessions/running", None, headers).await;
        assert_eq!(status, StatusCode::OK, "{headers:?}: {body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let ids = json["session_ids"]
            .as_array()
            .expect("session_ids is an array")
            .iter()
            .map(|id| id.as_str().unwrap().to_string())
            .collect();
        (body, ids)
    }

    /// `GET /sessions/running` named every chat holding a turn — private ones
    /// included — to a caller holding nothing but the daemon secret, and because
    /// the id appears while the turn runs and vanishes when it ends, POLLING it
    /// timed a private chat's turns.
    ///
    /// Measured on `main` (e7002972) against a live `biorouter serve`, with
    /// X-Secret-Key and no other header: `{"session_ids":["20260913_1"]}` for as
    /// long as that private chat held a turn, while `GET /sessions/20260913_1`
    /// answered 403 with the byte-identical body an id that never existed gets,
    /// `GET /sessions` omitted the row, and `GET /active_work` — the sibling
    /// closed on 2026-09-11 — answered `{"items":[]}` throughout.
    ///
    /// ⚠ **Phase 2's leak assertion is the cheap half; phases 2 and 3 together
    /// are what make this test worth having.** A route that refused the request
    /// outright, or answered `[]` to every unproven caller, satisfies "the
    /// secret-only caller does not see the private id" perfectly while breaking
    /// `biorouter session list`'s liveness on every public chat — a leak traded
    /// for a broken client. So phase 3 requires the PUBLIC id to survive for
    /// every caller, and phase 2 requires the secret-only body to be
    /// byte-identical to the body that caller gets when nothing is running,
    /// because an omission a caller can detect is the oracle the refusal is
    /// worded to withhold. The final `drop` pins that the turn map is read live,
    /// so phase 2 measured a running turn and not a row that is always absent.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_running_list_names_a_chat_only_to_a_caller_that_could_open_it() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Running list private (test fixture)").await;
        let public = seed_chat(
            &state,
            "Running list public (test fixture)",
            SessionClassification::Public,
        )
        .await;

        // PHASE 1 — nothing running. The body an omission has to be
        // indistinguishable from, observed rather than assumed.
        let (idle_body, idle_ids) = running_ids(state.clone(), &[]).await;
        assert!(
            !idle_ids.contains(&private.id().to_string())
                && !idle_ids.contains(&public.id().to_string()),
            "precondition: neither seeded chat holds a turn yet, got {idle_ids:?}"
        );

        // PHASE 2 — the PRIVATE chat alone holds a turn, which is the leak in
        // its purest form: on `main` this answered `{"session_ids":["<id>"]}`.
        // `try_begin_turn_idempotent` writes the in-memory turn map and never
        // consults the store, so this is the whole route path without running a
        // model.
        let private_turn = state
            .try_begin_turn_idempotent(
                private.id(),
                tokio_util::sync::CancellationToken::new(),
                None,
            )
            .expect("nothing holds the seeded private chat");
        let (secret_only_body, secret_only_ids) = running_ids(state.clone(), &[]).await;
        assert!(
            !secret_only_ids.contains(&private.id().to_string()),
            "a caller holding only the daemon secret was handed the id of a PRIVATE chat while \
             it held a turn: {secret_only_body}"
        );
        // ⚠ Byte-identical, not merely "the id is absent". A body that differed
        // at all — a `has_more`, a count, a different ordering — would let a
        // caller tell a running private chat from no private chat, which is the
        // oracle `SESSION_OUT_OF_REACH` is one sentence for two answers to
        // avoid, and which is how the sidebar's continuation value leaked a
        // count of the rows it hid.
        assert_eq!(
            secret_only_body, idle_body,
            "a secret-only caller can tell a running private chat from nothing running at all"
        );
        for (headers, label) in [
            (&[PROOF][..], "the person at the keyboard"),
            (&[PRIVATE_CAPABILITY][..], "a program on a private model"),
        ] {
            let (body, ids) = running_ids(state.clone(), headers).await;
            assert!(
                ids.contains(&private.id().to_string()),
                "{label} lost the private chat's running turn: {body}"
            );
        }

        // PHASE 3 — the PUBLIC chat holds one too. This is the half that says
        // the fix is a filter and not a refusal: a route that answered `[]` to
        // every unproven caller satisfies phase 2 perfectly while breaking
        // `biorouter session list`'s liveness on every public chat.
        let _public_turn = state
            .try_begin_turn_idempotent(
                public.id(),
                tokio_util::sync::CancellationToken::new(),
                None,
            )
            .expect("nothing holds the seeded public chat");
        for (headers, sees_private) in [
            (&[][..], false),
            (&[PROOF][..], true),
            (&[PRIVATE_CAPABILITY][..], true),
        ] {
            let (body, ids) = running_ids(state.clone(), headers).await;
            assert!(
                ids.contains(&public.id().to_string()),
                "{headers:?} lost the PUBLIC chat's running turn — a leak traded for a broken \
                 client: {body}"
            );
            assert_eq!(
                ids.contains(&private.id().to_string()),
                sees_private,
                "{headers:?}: the private chat's id was {} the running list — {body}",
                if sees_private { "missing from" } else { "in" }
            );
        }

        // The turn map is read LIVE: drop the private turn and the callers that
        // COULD see it stop seeing it, so phase 2 measured a running turn rather
        // than a row that is always there.
        drop(private_turn);
        let (body, ids) = running_ids(state.clone(), &[PROOF]).await;
        assert!(
            !ids.contains(&private.id().to_string()) && ids.contains(&public.id().to_string()),
            "the route must read the live turn map: {body}"
        );
    }

    /// Paging a FILTERED sidebar must still walk every visible row exactly
    /// once: a filter applied after `LIMIT` would hand back short, ragged pages
    /// and let `has_more` count the rows it hid.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_filtered_sidebar_pages_through_every_visible_chat_exactly_once() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let mut seeded = Vec::new();
        for i in 0..4 {
            seeded.push(
                seed_chat(
                    &state,
                    &format!("QA M1 paging public {i} (test fixture)"),
                    SessionClassification::Public,
                )
                .await,
            );
            seeded.push(
                seed_private_chat(&state, &format!("QA M1 paging private {i} (test fixture)"))
                    .await,
            );
        }
        let rows = sidebar_ids(&state, 3, &[]).await;
        let mut deduped = rows.clone();
        deduped.sort();
        deduped.dedup();
        assert_eq!(
            rows.len(),
            deduped.len(),
            "a filtered page repeated a row: {rows:?}"
        );
        for chat in &seeded {
            let tier = state
                .session_manager()
                .get_session(chat.id(), false)
                .await
                .unwrap()
                .privacy_tier;
            assert_eq!(
                rows.contains(&chat.id().to_string()),
                tier == SessionClassification::Public,
                "{} ({tier:?}) was {} the unproven sidebar",
                chat.id(),
                if rows.contains(&chat.id().to_string()) {
                    "in"
                } else {
                    "missing from"
                }
            );
        }
    }

    /// `GET /schedule/list` named, for every schedule on the machine, the chat
    /// that created it and the chat each running one is running in — to any
    /// holder of the daemon secret.
    ///
    /// ⚠ **Redaction, not omission, and this is the one listing where that is
    /// right.** Everywhere else a row IS its chat's content, so the row goes.
    /// A schedule is not a chat: it is a cron line and a workflow path that
    /// merely *name* chats, and an idle or paused schedule names none at all.
    /// Dropping rows here by the "names no chat is unreadable" rule the sibling
    /// routes use would therefore hide every non-running schedule from every
    /// ordinary caller — emptying the Schedules interface in order to close an
    /// association. So the rows all stay and the two chat-naming FIELDS go.
    ///
    /// The decision is exercised here rather than over HTTP because seeding a
    /// schedule needs `add_scheduled_job`, which registers a task on the
    /// process-global tokio-cron-scheduler while every `#[tokio::test]` brings
    /// its own runtime: it succeeds alone and fails with `CantAdd` in the suite
    /// — measured, not assumed. The chats, their tiers and the caller are all
    /// real; only the rows are hand-built. The route's wiring to the function
    /// under test is asserted separately, below.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_schedule_listing_names_only_the_chats_the_caller_could_open() {
        use biorouter::scheduler::ScheduledJob;
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Schedule list private (test fixture)").await;
        let public = seed_chat(
            &state,
            "Schedule list public (test fixture)",
            SessionClassification::Public,
        )
        .await;

        let row = |id: &str, chat: Option<&str>, running: bool| ScheduledJob {
            id: id.to_string(),
            source: format!("/tmp/{id}.yaml"),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: running,
            paused: false,
            current_session_id: running.then(|| chat.unwrap().to_string()),
            process_start_time: running.then(chrono::Utc::now),
            run_count: 0,
            max_runs: None,
            creator_session_id: chat.map(str::to_owned),
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        };

        for (headers, sees_private) in [(Vec::new(), false), (vec![PROOF], true)] {
            let mut map = HeaderMap::new();
            for (name, value) in &headers {
                map.insert(
                    axum::http::HeaderName::from_static("x-user-action"),
                    value.parse().unwrap(),
                );
                let _ = name;
            }
            let caller = http_caller(&map).await;
            let mut jobs = vec![
                row("sched-in-private", Some(private.id()), true),
                row("sched-in-public", Some(public.id()), true),
                row("sched-made-by-private", Some(private.id()), false),
                // The row my objection to a row-level rule was about: it names
                // no chat at all, and it must survive for EVERY caller.
                row("sched-idle-nameless", None, false),
            ];
            crate::routes::schedule::redact_unreachable_chats(
                &caller,
                state.session_manager(),
                &mut jobs,
            )
            .await;

            assert_eq!(jobs.len(), 4, "a row was dropped; rows must never be");
            assert!(
                jobs.iter().any(|j| j.id == "sched-idle-nameless"),
                "the idle schedule that names no chat was dropped — the exact regression \
                 redaction exists to avoid"
            );

            let private_named = jobs.iter().any(|j| {
                j.current_session_id.as_deref() == Some(private.id())
                    || j.creator_session_id.as_deref() == Some(private.id())
            });
            assert_eq!(
                private_named,
                sees_private,
                "a private chat was {} the schedule listing (proof: {sees_private})",
                if private_named {
                    "named in"
                } else {
                    "missing from"
                }
            );

            // The gate is inert on public chats, here as everywhere.
            assert!(
                jobs.iter().any(|j| {
                    j.current_session_id.as_deref() == Some(public.id())
                        && j.creator_session_id.as_deref() == Some(public.id())
                }),
                "a public chat's schedule stopped naming it"
            );
        }
    }

    /// The route is actually wired to the redaction the test above exercises.
    /// Without this, that test would keep passing while `list_schedules` handed
    /// the unredacted rows straight out.
    #[test]
    fn the_schedule_listing_route_redacts_before_it_answers() {
        let schedule_rs = include_str!("schedule.rs");
        let handler = crate::routes::body_of(schedule_rs, "async fn list_schedules(");
        let redact = handler
            .find("redact_unreachable_chats(")
            .expect("`GET /schedule/list` does not redact the chats it names");
        let answer = handler
            .find("Ok(Json(ListSchedulesResponse")
            .expect("`list_schedules` no longer answers with ListSchedulesResponse");
        assert!(
            redact < answer,
            "`list_schedules` answers before it redacts the chat-naming fields"
        );
    }

    /// `GET /schedule/{id}/sessions` lists a schedule's runs by name and
    /// directory — the same rows, through a different door.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_schedules_run_list_is_filtered_like_every_other_listing() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        const SCHEDULE: &str = "qa-m1-probe-schedule";
        let private = seed_private_chat(&state, "QA M1 scheduled private (test fixture)").await;
        let public = seed_chat(
            &state,
            "QA M1 scheduled public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        for chat in [&private, &public] {
            state
                .session_manager()
                .update(chat.id())
                .schedule_id(Some(SCHEDULE.to_string()))
                .apply()
                .await
                .unwrap();
        }
        for (headers, sees_private) in [(&[][..], false), (&[PROOF][..], true)] {
            let (status, body) = call(
                state.clone(),
                "GET",
                &format!("/schedule/{SCHEDULE}/sessions?limit=50"),
                None,
                headers,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body.contains(public.id()));
            assert_eq!(
                body.contains(private.id()),
                sees_private,
                "{headers:?}: {body}"
            );
        }
    }

    /// A marker-carrying row in the process-wide active-work registry, with a
    /// cancel action that records whether it fired.
    ///
    /// ⚠ The registry is process-global and other tests in this binary register
    /// into it concurrently, so every assertion below is about THESE ids and
    /// markers and never about the size or shape of the whole list.
    struct RunningWork {
        guard: biorouter_mcp::active_work::ActiveWorkGuard,
        stopped: Arc<std::sync::atomic::AtomicBool>,
    }

    impl RunningWork {
        fn register(
            kind: biorouter_mcp::active_work::ActiveWorkKind,
            marker: &str,
            owner: Option<&str>,
        ) -> Self {
            let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = stopped.clone();
            let guard = biorouter_mcp::active_work::ActiveWorkGuard::register(
                kind,
                format!("{marker}-title"),
                Some(format!("{marker}-detail")),
                owner.map(str::to_string),
                Some(Arc::new(move || {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst)
                })),
            );
            Self { guard, stopped }
        }

        fn id(&self) -> &str {
            self.guard.id()
        }

        fn stopped(&self) -> bool {
            self.stopped.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// The ids `GET /active_work` hands this caller, compared EXACTLY — a
    /// substring test would read `sub-1` as present whenever `sub-12` is.
    fn active_work_ids(body: &str) -> std::collections::HashSet<String> {
        let json: serde_json::Value =
            serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"));
        json["items"]
            .as_array()
            .unwrap_or_else(|| panic!("no `items` array: {body}"))
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    }

    /// `GET /active_work` lists every running background job, subagent,
    /// detached turn and scheduled run, and each row carries its chat's id and a
    /// title and detail holding the SHELL COMMAND or TASK PROMPT — the chat's
    /// content, handed to a caller holding nothing but the daemon secret. It is
    /// filtered now exactly as `GET /sessions` is: a row is shown to a caller
    /// that could open its chat, omitted (never redacted) for any other.
    ///
    /// ⚠ **A row that names no chat is answered as a private chat's row**, and so
    /// is one whose chat this daemon cannot read. Its command came from SOME
    /// chat, and the registry cannot say which; showing it to a public caller
    /// would be the one way left to read a private chat's commands.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn running_work_is_listed_only_to_a_caller_that_could_open_its_chat() {
        use biorouter_mcp::active_work::ActiveWorkKind;
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Active work private (test fixture)").await;
        let public = seed_chat(
            &state,
            "Active work public (test fixture)",
            SessionClassification::Public,
        )
        .await;

        let in_public = RunningWork::register(
            ActiveWorkKind::BackgroundJob,
            "awl-public-marker",
            Some(public.id()),
        );
        let withheld = [
            (
                RunningWork::register(
                    ActiveWorkKind::Subagent,
                    "awl-private-marker",
                    Some(private.id()),
                ),
                "awl-private-marker",
                "a private chat's work",
            ),
            (
                RunningWork::register(
                    ActiveWorkKind::ForegroundCommand,
                    "awl-unowned-marker",
                    None,
                ),
                "awl-unowned-marker",
                "work that names no chat",
            ),
            (
                RunningWork::register(
                    ActiveWorkKind::DetachedTurn,
                    "awl-dangling-marker",
                    Some("29990101_99999"),
                ),
                "awl-dangling-marker",
                "work whose chat this daemon cannot read",
            ),
        ];

        for (headers, sees_all) in [
            (&[][..], false),
            (&[PROOF][..], true),
            (&[PRIVATE_CAPABILITY][..], true),
        ] {
            let (status, body) = call(state.clone(), "GET", "/active_work", None, headers).await;
            assert_eq!(status, StatusCode::OK, "{headers:?}: {body}");
            let ids = active_work_ids(&body);
            assert!(
                ids.contains(in_public.id()) && body.contains("awl-public-marker-detail"),
                "{headers:?} lost a public chat's work: {body}"
            );
            for (work, marker, what) in &withheld {
                assert_eq!(
                    ids.contains(work.id()),
                    sees_all,
                    "{headers:?}: {what} listed = {}",
                    ids.contains(work.id())
                );
                if !sees_all {
                    assert!(
                        !body.contains(marker),
                        "{headers:?} leaked {what}'s command or prompt without its id: {body}"
                    );
                }
            }
        }
    }

    /// `POST /active_work/{id}/cancel` stopped any of those rows by its registry
    /// id, for a caller holding nothing but the daemon secret. The id is
    /// resolved to the chat that owns the work and the READ's own gate is
    /// applied, so stopping a chat's work is never easier than reading the chat:
    /// the same status, the same bytes — and the same answer for work that names
    /// no chat, for a handle that names nothing, and for a schedule that is not
    /// running, so a refusal says nothing about which it was.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn running_work_is_cancelled_only_by_a_caller_that_could_open_its_chat() {
        use biorouter_mcp::active_work::ActiveWorkKind;
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "Active work cancel private (test fixture)").await;
        let public = seed_chat(
            &state,
            "Active work cancel public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let in_private = RunningWork::register(
            ActiveWorkKind::Subagent,
            "awc-private-marker",
            Some(private.id()),
        );
        let unowned = RunningWork::register(
            ActiveWorkKind::ForegroundCommand,
            "awc-unowned-marker",
            None,
        );
        let in_public = RunningWork::register(
            ActiveWorkKind::BackgroundJob,
            "awc-public-marker",
            Some(public.id()),
        );
        let cancel = |id: &str| format!("/active_work/{id}/cancel");

        // The words the read itself answers this caller with.
        let read = call(
            state.clone(),
            "GET",
            &format!("/sessions/{}", private.id()),
            None,
            &[],
        )
        .await;
        assert_eq!(
            read,
            (StatusCode::FORBIDDEN, SESSION_OUT_OF_REACH.to_string())
        );

        for (id, what) in [
            (in_private.id(), "a private chat's work"),
            (unowned.id(), "work that names no chat"),
            ("bg-999999999", "a handle that names nothing"),
            (
                "sched:awc-no-such-schedule",
                "a schedule that is not running",
            ),
        ] {
            let answer = call(state.clone(), "POST", &cancel(id), None, &[]).await;
            assert_eq!(
                answer, read,
                "{what} was not refused exactly as the private chat's read is"
            );
        }
        assert!(
            !in_private.stopped(),
            "a caller holding only the daemon secret stopped a private chat's work"
        );
        assert!(
            !unowned.stopped(),
            "a caller holding only the daemon secret stopped work that names no chat"
        );

        // A public chat's work is still anyone's to stop, as it always was.
        let (status, body) = call(state.clone(), "POST", &cancel(in_public.id()), None, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(in_public.stopped());

        // The person at the keyboard, and a program on a private model, stop
        // anything — and are told the truth about a handle that names nothing.
        let (status, body) = call(
            state.clone(),
            "POST",
            &cancel(in_private.id()),
            None,
            &[PROOF],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(in_private.stopped());
        let (status, body) = call(
            state.clone(),
            "POST",
            &cancel(unowned.id()),
            None,
            &[PRIVATE_CAPABILITY],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(unowned.stopped());
        let (status, _) = call(
            state.clone(),
            "POST",
            &cancel("bg-999999999"),
            None,
            &[PROOF],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// The knowledge-base layer, through the tree the daemon SERVES: nested
    /// under `/knowledge` by `configure`, beneath `gate_knowledge_active`. Every
    /// other test of it drives `knowledge::router` bare, and a layer that reads
    /// its `{id}` from the matched route is exactly the kind of thing `nest` can
    /// change underneath it.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_knowledge_base_gate_fires_under_the_served_router_tree() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let kb = format!("qa-h2-served-{}", std::process::id());
        let root = state.knowledge_service.root().to_path_buf();
        state
            .knowledge_service
            .create_base(&kb, "QA H2", None)
            .unwrap();
        let page = root.join(&kb).join("knowledge").join("x.md");
        std::fs::create_dir_all(page.parent().unwrap()).unwrap();
        std::fs::write(&page, "# x\n\nqa-h2-served-marker\n").unwrap();
        biorouter_mcp::knowledge::tier::raise_unlocked(&root, &kb, true).unwrap();

        let uri = format!("/knowledge/bases/{kb}/page?path=knowledge/x.md");
        let (status, body) = call(state.clone(), "GET", &uri, None, &[]).await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::FORBIDDEN, KNOWLEDGE_BASE_OUT_OF_REACH),
            "the served tree handed a secret-only caller a private base's page"
        );
        let (status, body) = call(state.clone(), "GET", &uri, None, &[PROOF]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("qa-h2-served-marker"));
        let (status, body) = call(state.clone(), "GET", "/knowledge/bases", None, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            !body.contains(&kb),
            "the served list named a private base: {body}"
        );

        let _ = state.knowledge_service.delete_base_async(&kb, None).await;
    }

    /// Appears in the seeded knowledge pages and nowhere else.
    const KB_SENTINEL: &str = "qa-h2-lib-sweep-marker-not-real-data";

    /// Two bases in the served tree's knowledge store, each with one page and
    /// one commit; the first is then ratcheted private the way a private chat's
    /// ingest leaves it. Deleted on drop — including when an assertion fails —
    /// because every test in this binary shares that store.
    struct SeededBases {
        state: Arc<AppState>,
        private: String,
        public: String,
        /// The private base's newest commit, for the history-shaped routes.
        sha: String,
    }

    impl Drop for SeededBases {
        fn drop(&mut self) {
            let root = self.state.knowledge_service.root().to_path_buf();
            for id in [&self.private, &self.public] {
                let _ = self.state.knowledge_service.delete_base(id);
                let _ = std::fs::remove_dir_all(root.join(id));
            }
        }
    }

    async fn seed_bases(state: &Arc<AppState>, label: &str) -> SeededBases {
        let pid = std::process::id();
        let mut seeded = SeededBases {
            state: state.clone(),
            private: format!("qa-{label}-private-{pid}"),
            public: format!("qa-{label}-public-{pid}"),
            sha: String::new(),
        };
        for (id, name) in [
            (seeded.private.clone(), "QA private base (test fixture)"),
            (seeded.public.clone(), "QA public base (test fixture)"),
        ] {
            let (status, body) = call(
                state.clone(),
                "POST",
                "/knowledge/bases",
                Some(serde_json::json!({ "id": id, "name": name })),
                &[PROOF],
            )
            .await;
            assert_eq!(status, StatusCode::OK, "creating {id}: {body}");
            let (status, body) = call(
                state.clone(),
                "PUT",
                &format!("/knowledge/bases/{id}/pages/knowledge/x.md"),
                Some(serde_json::json!({
                    "content": biorouter_mcp::knowledge::page_fixtures::valid_page(
                        "note",
                        "X",
                        &format!("# X\n\n{KB_SENTINEL} in {id}"),
                    ),
                    "commit_message": "seed",
                })),
                &[PROOF],
            )
            .await;
            assert_eq!(status, StatusCode::OK, "seeding {id}: {body}");
        }
        let root = state.knowledge_service.root().to_path_buf();
        biorouter_mcp::knowledge::tier::raise_unlocked(&root, &seeded.private, true).unwrap();
        let (status, body) = call(
            state.clone(),
            "GET",
            &format!("/knowledge/bases/{}/history", seeded.private),
            None,
            &[PROOF],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let history: serde_json::Value = serde_json::from_str(&body).unwrap();
        seeded.sha = history[0]["commit_sha"].as_str().unwrap().to_string();
        seeded
    }

    /// **`POST /knowledge/bases` was an existence oracle**, as a named
    /// regression test (adversarial security review 2026-09-12, MEDIUM).
    ///
    /// Create refuses an id that is taken, and it used to say so for a
    /// **private** base — to a caller holding nothing but the daemon secret, with
    /// the machine's absolute config path in the body. KB ids are user-authored
    /// names, so a short dictionary enumerated the private bases the listing
    /// deliberately omits.
    ///
    /// What is asserted is indistinguishability, byte for byte: the id of a
    /// private base, the id of a public base and an id that has never existed all
    /// get the SAME answer. That is only checkable if the answer does not depend
    /// on the id, which is why `mints_knowledge_base` does not take one.
    ///
    /// And the user is unaffected: with the proof, the collision is reported
    /// truthfully, a free id is created — and neither answer names a path.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn creating_a_base_cannot_be_used_to_ask_which_private_bases_exist() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let bases = seed_bases(&state, "create-oracle").await;
        let absent = format!("qa-create-oracle-absent-{}", std::process::id());

        let mint = |id: String, headers: Vec<(&'static str, &'static str)>| {
            let state = state.clone();
            async move {
                call(
                    state,
                    "POST",
                    "/knowledge/bases",
                    Some(serde_json::json!({ "id": id, "name": "minted by a probe" })),
                    &headers,
                )
                .await
            }
        };

        // The caller AR-11 measured: the daemon secret and nothing else.
        let private = mint(bases.private.clone(), vec![]).await;
        let public = mint(bases.public.clone(), vec![]).await;
        let free = mint(absent.clone(), vec![]).await;
        assert_eq!(
            private,
            (
                StatusCode::FORBIDDEN,
                KNOWLEDGE_BASE_OUT_OF_REACH.to_string()
            ),
            "a private base's id was answered differently from every other id"
        );
        assert_eq!(
            public, private,
            "a taken PUBLIC id and a taken PRIVATE id must be answered the same way here, or \
             the difference between them is the oracle"
        );
        assert_eq!(
            free, private,
            "an id that does not exist was answered differently from a private base's id, which \
             is the oracle: 403 means taken by something this caller may not see"
        );
        // …and the person at the keyboard is told the truth, without a path.
        let (status, collision) = mint(bases.private.clone(), vec![PROOF]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{collision}");
        assert!(
            collision.contains("already exists"),
            "the user was not told the id is taken: {collision}"
        );

        // No body on this route names a directory, whichever caller asked.
        let root = state
            .knowledge_service
            .root()
            .to_string_lossy()
            .into_owned();
        for body in [&private.1, &public.1, &free.1, &collision] {
            assert!(
                !body.contains(&root),
                "an error body on the create path named the knowledge root: {body}"
            );
            assert!(
                !body.contains(&format!("/{}", bases.private)),
                "an error body on the create path named a base's directory: {body}"
            );
        }

        let (status, body) = mint(absent.clone(), vec![PROOF]).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the user can no longer create a knowledge base: {body}"
        );
        let _ = state.knowledge_service.delete_base(&absent);
        let _ = std::fs::remove_dir_all(state.knowledge_service.root().join(&absent));
    }

    /// `crates/biorouter-server/src/routes/knowledge.rs`, as text, for the router
    /// shape assertions below. `include_str!` rather than a runtime read so a
    /// moved file is a compile error rather than a skipped check.
    const KNOWLEDGE_ROUTES_SOURCE: &str = include_str!("knowledge.rs");

    /// The body of a top-level `fn` in a `routes/*.rs` file: from its first `{`
    /// to the first line that is a bare `}` in column 0.
    ///
    /// A brace counter would be the obvious implementation and is the wrong one
    /// here: the bodies this reads are full of `"{id}"` and `"{*page_path}"`
    /// literals. Column-0 `}` is what `cargo fmt` guarantees for a top-level
    /// item, and nothing inside a function body can produce one.
    ///
    /// ⚠ **Line comments are removed**, and the first draft of this did not do
    /// that — a comment in `router()` reading "applied here, to the whole of
    /// `base_routes()`" made the single-consumer assertion below count two. A
    /// scanner that reads prose as code is the failure mode `privacy_guard_wiring`
    /// was written to avoid; the same applies here. Nothing in these bodies puts
    /// `//` inside a string literal, which is the case this does not handle.
    #[allow(clippy::string_slice)] // every index comes from `find`: a char boundary
    fn top_level_fn_body(source: &str, signature: &str) -> String {
        let start = source
            .find(signature)
            .unwrap_or_else(|| panic!("`{signature}` is not in knowledge.rs any more"));
        let after = &source[start..];
        let open = after
            .find('{')
            .unwrap_or_else(|| panic!("`{signature}` has no body"));
        let rest = &after[open + 1..];
        let end = rest
            .find("\n}\n")
            .unwrap_or_else(|| panic!("`{signature}` is not closed in column 0"));
        rest[..end]
            .lines()
            .map(|line| match line.find("//") {
                Some(at) => &line[..at],
                None => line,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Every `.route("<path>", <verbs>)` in a router-builder body, as
    /// `(path, methods)`.
    #[allow(clippy::string_slice)] // every index comes from `find`: a char boundary
    fn registered_routes(body: &str) -> Vec<(String, Vec<String>)> {
        body.split(".route(")
            .skip(1)
            .map(|chunk| {
                let quote = chunk
                    .find('"')
                    .unwrap_or_else(|| panic!("a `.route(` with no path literal: {chunk:.80}"));
                let rest = &chunk[quote + 1..];
                let close = rest.find('"').expect("unterminated route path literal");
                let path = rest[..close].to_string();
                let args = &rest[close + 1..];
                let methods = ["get", "post", "put", "delete", "patch"]
                    .into_iter()
                    .filter(|verb| args.contains(&format!("{verb}(")))
                    .map(str::to_uppercase)
                    .collect();
                (path, methods)
            })
            .collect()
    }

    /// Does `uri` (a concrete request path, `/knowledge` prefix and query string
    /// included) match the axum route pattern `pattern` (`/bases/{id}/…`)?
    fn uri_matches_route(uri: &str, pattern: &str) -> bool {
        let path = uri.split('?').next().unwrap_or(uri);
        let path = path.strip_prefix("/knowledge").unwrap_or(path);
        let mut actual = path.trim_start_matches('/').split('/');
        let expected: Vec<&str> = pattern.trim_start_matches('/').split('/').collect();
        for (index, segment) in expected.iter().enumerate() {
            if segment.starts_with("{*") {
                // A wildcard capture eats the whole remainder, which must be
                // non-empty.
                return actual.next().is_some();
            }
            let Some(got) = actual.next() else {
                return false;
            };
            if segment.starts_with('{') {
                if got.is_empty() {
                    return false;
                }
            } else if *segment != got {
                return false;
            }
            if index + 1 == expected.len() {
                return actual.next().is_none();
            }
        }
        false
    }

    /// **The guarantee the doc used to assert and axum does not provide**
    /// (adversarial security review 2026-09-12, MEDIUM).
    ///
    /// `Router::route_layer` wraps the routes that exist when it is called and
    /// nothing added afterwards, so "every `/bases/{id}` route is gated" is a
    /// property of how `knowledge.rs` is *written*, not of what axum promises.
    /// The restructure makes the natural edit safe — the layer is applied to
    /// `base_routes()`'s return value at its one call site — and this reads the
    /// file to check the three things that restructure depends on, plus the one
    /// thing the restructure cannot give: that the probe list the H2 tests drive
    /// actually reaches every route registered.
    #[test]
    fn every_route_that_names_a_base_is_inside_the_gated_sub_router() {
        let gated = top_level_fn_body(
            KNOWLEDGE_ROUTES_SOURCE,
            "fn base_routes() -> Router<Arc<KnowledgeService>>",
        );
        let outer = top_level_fn_body(KNOWLEDGE_ROUTES_SOURCE, "pub fn router(svc: Arc<Knowledge");

        // 1. No route that names a base is registered outside the sub-router.
        for (path, _) in registered_routes(&outer) {
            assert!(
                !path.contains('{'),
                "`{path}` captures a path parameter and is registered on the UNGATED outer \
                 router. Every route that names a base belongs in `base_routes()`."
            );
        }

        // 2. The sub-router does not gate itself, and its one consumer does —
        //    immediately, so nothing can be appended between the two.
        assert!(
            !gated.contains("route_layer"),
            "`base_routes()` applies its own layer again. That is the snapshot trap: a route \
             appended after that call is silently ungated."
        );
        assert_eq!(
            outer.matches("base_routes()").count(),
            1,
            "`base_routes()` has more than one consumer; each would need its own gate"
        );
        let consumed = outer.split_once("base_routes()").expect("checked above").1;
        assert!(
            consumed.trim_start().starts_with(".route_layer("),
            "`base_routes()` is consumed without `.route_layer(` immediately after it"
        );
        assert!(
            consumed.contains("gate_knowledge_base"),
            "the layer applied to `base_routes()` is not `gate_knowledge_base`"
        );

        // 3. …and the probe list the H2 tests drive covers every one of them, so
        //    "each route refuses" is measured rather than assumed.
        let probes = base_addressing_routes("probe-kb", "deadbeef", "other-kb");
        let registered = registered_routes(&gated);
        assert!(
            registered.len() >= 20,
            "only {} `/bases/{{id}}` routes were found; the scanner has stopped reading \
             knowledge.rs",
            registered.len()
        );
        for (path, methods) in &registered {
            assert!(
                !methods.is_empty(),
                "no HTTP method was read off `{path}`; the scanner needs a new verb"
            );
            for method in methods {
                assert!(
                    probes
                        .iter()
                        .any(|(probe_method, uri, _)| probe_method == method
                            && uri_matches_route(uri, path)),
                    "`{method} {path}` is gated but never probed: add it to \
                     `base_addressing_routes` so the H2 tests drive it against a real private \
                     base"
                );
            }
        }
    }

    /// The scanner's own corners, so a silently-matching-everything matcher
    /// cannot make the assertion above vacuous.
    #[test]
    fn the_route_scanner_reads_paths_methods_and_matches_exactly() {
        let parsed = registered_routes(
            r#"
            .route("/bases/{id}", get(a).put(b).delete(c))
            .route("/bases/{id}/pages/{*page_path}", get(d).put(e))
            .route("/active", post(f))
            "#,
        );
        assert_eq!(
            parsed,
            vec![
                (
                    "/bases/{id}".to_string(),
                    vec!["GET".to_string(), "PUT".to_string(), "DELETE".to_string()]
                ),
                (
                    "/bases/{id}/pages/{*page_path}".to_string(),
                    vec!["GET".to_string(), "PUT".to_string()]
                ),
                ("/active".to_string(), vec!["POST".to_string()]),
            ]
        );

        assert!(uri_matches_route("/knowledge/bases/kb1", "/bases/{id}"));
        assert!(uri_matches_route(
            "/knowledge/bases/kb1/page?path=knowledge/x.md",
            "/bases/{id}/page"
        ));
        assert!(uri_matches_route(
            "/knowledge/bases/kb1/pages/knowledge/x.md",
            "/bases/{id}/pages/{*page_path}"
        ));
        assert!(!uri_matches_route(
            "/knowledge/bases/kb1/pages",
            "/bases/{id}/pages/{*page_path}"
        ));
        assert!(!uri_matches_route(
            "/knowledge/bases/kb1/tier",
            "/bases/{id}"
        ));
        assert!(!uri_matches_route(
            "/knowledge/bases/kb1",
            "/bases/{id}/tier"
        ));
        assert!(!uri_matches_route(
            "/knowledge/bases/kb1/graph",
            "/bases/{id}/tier"
        ));
    }

    /// Every route under `/knowledge/bases/{id}` in the served tree, as
    /// `(method, uri, body)`. Macros name a provider the registry does not
    /// know, so an admitted one stops with a 400 long before any model.
    ///
    /// ⚠ **Destructive last**, for the reason the chat sweep gives.
    ///
    /// ⚠ **This list is checked for completeness**, by
    /// `every_route_that_names_a_base_is_inside_the_gated_sub_router`: a route
    /// added to `knowledge::base_routes` and not added here fails that test.
    fn base_addressing_routes(
        id: &str,
        sha: &str,
        other: &str,
    ) -> Vec<(&'static str, String, Option<serde_json::Value>)> {
        let model = serde_json::json!({ "provider": "qa-h2-no-such-provider", "model": "m" });
        let page = biorouter_mcp::knowledge::page_fixtures::valid_page(
            "note",
            "X",
            "overwritten by an unproven caller",
        );
        let base = format!("/knowledge/bases/{id}");
        vec![
            ("GET", base.clone(), None),
            ("GET", format!("{base}/tier"), None),
            ("GET", format!("{base}/graph"), None),
            ("GET", format!("{base}/location"), None),
            ("GET", format!("{base}/page?path=knowledge/x.md"), None),
            ("GET", format!("{base}/pages"), None),
            ("GET", format!("{base}/pages/knowledge/x.md"), None),
            ("GET", format!("{base}/history"), None),
            (
                "POST",
                format!("{base}/preview"),
                Some(serde_json::json!({ "commit_sha": sha, "path": "knowledge/x.md" })),
            ),
            ("GET", format!("{base}/export"), None),
            (
                "POST",
                format!("{base}/query"),
                Some(serde_json::json!({ "question": "what is in it?", "model": model })),
            ),
            (
                "POST",
                format!("{base}/lint"),
                Some(serde_json::json!({ "model": model })),
            ),
            ("POST", format!("{base}/sources/s1/reclassify"), None),
            (
                "POST",
                format!("{base}/tier"),
                Some(serde_json::json!({ "tier": "public" })),
            ),
            (
                "POST",
                format!("{base}/merge"),
                Some(serde_json::json!({ "source_kb_id": other })),
            ),
            (
                "PUT",
                format!("{base}/sources/s1/credibility"),
                Some(serde_json::json!({})),
            ),
            (
                "PUT",
                base.clone(),
                Some(serde_json::json!({ "name": "renamed by an unproven caller" })),
            ),
            (
                "PUT",
                format!("{base}/default-model"),
                Some(serde_json::json!({ "model": model })),
            ),
            (
                "PUT",
                format!("{base}/pages/knowledge/x.md"),
                Some(serde_json::json!({ "content": page, "commit_message": "overwrite" })),
            ),
            (
                "POST",
                format!("{base}/raw"),
                Some(serde_json::json!({ "text": "an unproven raw source", "title": "t" })),
            ),
            (
                "POST",
                format!("{base}/ingest"),
                Some(serde_json::json!({ "source": { "text": "t" }, "model": model })),
            ),
            (
                "POST",
                format!("{base}/ingest-conversation"),
                Some(serde_json::json!({ "session_ids": ["29990101_1"], "model": model })),
            ),
            (
                "POST",
                format!("{base}/restore"),
                Some(serde_json::json!({ "commit_sha": sha })),
            ),
            ("DELETE", base, None),
        ]
    }

    /// **H2, through the tree the daemon serves and in the binary CI runs.**
    /// Every route that names a knowledge base answers a caller holding only
    /// the daemon secret, on a private base, exactly as the page read does —
    /// the same status and the same bytes — and answers a base that does not
    /// exist the same way. The person at the keyboard still reads all of it,
    /// and a public base is untouched.
    ///
    /// `tests/knowledge_routes.rs` (`h2_http_barrier`) sweeps the bare router
    /// as well, but CI runs `cargo test --workspace --lib --bins`, so that
    /// binary is not what keeps this door shut; this test is.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn every_route_that_names_a_private_base_refuses_it_exactly_as_the_read_does() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let bases = seed_bases(&state, "h2-sweep").await;
        let absent = format!("qa-h2-sweep-absent-{}", std::process::id());
        let page_read = |id: &str| format!("/knowledge/bases/{id}/page?path=knowledge/x.md");

        let (read_status, read_body) =
            call(state.clone(), "GET", &page_read(&bases.private), None, &[]).await;
        assert_eq!(
            (read_status, read_body.as_str()),
            (StatusCode::FORBIDDEN, KNOWLEDGE_BASE_OUT_OF_REACH),
            "the read path's refusal is what every route below is compared against"
        );

        let mut leaks = Vec::new();
        for id in [bases.private.as_str(), absent.as_str()] {
            for (method, uri, body) in base_addressing_routes(id, &bases.sha, &bases.public) {
                let (status, got) = call(state.clone(), method, &uri, body, &[]).await;
                if status != read_status || got != read_body {
                    leaks.push(format!("{method} {uri} -> {status}: {got:.160}"));
                }
            }
        }
        assert!(
            leaks.is_empty(),
            "a caller holding nothing but the daemon secret was answered differently from the \
             page read by {} route(s):\n  {}",
            leaks.len(),
            leaks.join("\n  ")
        );

        // …and nothing moved: still there, still private, same page.
        let root = state.knowledge_service.root().to_path_buf();
        assert!(biorouter_mcp::knowledge::tier::is_private(
            &root,
            &bases.private
        ));
        let on_disk =
            std::fs::read_to_string(root.join(&bases.private).join("knowledge/x.md")).unwrap();
        assert!(
            on_disk.contains(KB_SENTINEL),
            "an unproven caller rewrote a private page"
        );

        // The listing omits the private base — its id and its name — from the
        // same caller, and shows it to the user.
        let (status, body) = call(state.clone(), "GET", "/knowledge/bases", None, &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains(&bases.public), "{body}");
        assert!(
            !body.contains(&bases.private) && !body.contains("QA private base"),
            "the served list named a private base to a secret-only caller: {body}"
        );
        let (status, body) = call(state.clone(), "GET", "/knowledge/bases", None, &[PROOF]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains(&bases.private), "{body}");

        // The other half: "refuse everyone" would pass everything above.
        for (method, uri, body) in base_addressing_routes(&bases.private, &bases.sha, "")
            .into_iter()
            .filter(|(method, _, _)| *method == "GET")
        {
            let (status, got) = call(state.clone(), method, &uri, body, &[PROOF]).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {got:.200}");
        }
        let (status, got) = call(
            state.clone(),
            "GET",
            &page_read(&bases.private),
            None,
            &[PROOF],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert!(got.contains(KB_SENTINEL), "{got}");
        let (status, _) = call(
            state.clone(),
            "GET",
            &format!("/knowledge/bases/{absent}"),
            None,
            &[PROOF],
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the user is entitled to know the base is not there"
        );
        let (status, got) = call(state.clone(), "GET", &page_read(&bases.public), None, &[]).await;
        assert_eq!(status, StatusCode::OK, "a public base was refused: {got}");
        assert!(got.contains(KB_SENTINEL));
    }

    /// The browser token a `biorouter serve` launch would have minted. Distinct
    /// from every other cookie value in this binary's tests.
    const SERVED_TOKEN: &str = "5d0c9b8a7f6e5d4c3b2a19f8e7d6c5b4";

    /// **SD-10, in the binary CI runs.** A `serve` daemon's own interface —
    /// told apart by the served document's cookie — keeps the listing and
    /// knowledge-base reach its operator's private provider implies; the same
    /// request without the cookie, or with the wrong one, is a public caller;
    /// and the cookie opens no transcript — `GET /sessions/{id}` and `DELETE`
    /// refuse it exactly as they refuse the secret alone.
    ///
    /// ⚠ It installs the operator standing into this test binary for good (a
    /// `OnceLock`, as in the daemon). That is harmless to every other test here
    /// because the standing is earned only by a request carrying this exact
    /// cookie, and none of them sends it. The keyless arm — how `serve` really
    /// starts its daemon — needs a binary with no user-action key, and is
    /// `tests/serve_operator_reach.rs`.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_served_interface_keeps_its_listing_reach_and_gains_no_transcript() {
        install_test_user_action_key();
        biorouter_server::auth::install_served_operator(
            SERVED_TOKEN.to_string(),
            ProviderTier::Private,
        );
        let cookie = format!("biorouter_session={SERVED_TOKEN}");
        let mut probe = HeaderMap::new();
        probe.insert(axum::http::header::COOKIE, cookie.parse().unwrap());
        assert_eq!(
            served_operator_capability(&probe),
            ProviderTier::Private,
            "a different serve operator was installed into this binary first; this test's \
             premise does not hold"
        );

        let state = AppState::new().await.unwrap();
        let private = seed_private_chat(&state, "SD-10 served private (test fixture)").await;
        let bases = seed_bases(&state, "sd10").await;
        let work = RunningWork::register(
            biorouter_mcp::active_work::ActiveWorkKind::Subagent,
            "sd10-work-marker",
            Some(private.id()),
        );
        let served = [("cookie", cookie.as_str())];
        let wrong = [(
            "cookie",
            "biorouter_session=00000000000000000000000000000000",
        )];

        for (headers, operator) in [(&served[..], true), (&[][..], false), (&wrong[..], false)] {
            let (status, body) = call(state.clone(), "GET", "/sessions", None, headers).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(
                body.contains(private.id()),
                operator,
                "GET /sessions {headers:?}"
            );
            let ids = sidebar_ids(&state, 50, headers).await;
            assert_eq!(ids.contains(&private.id().to_string()), operator);

            // Running work is a listing, so it keeps the operator's reach too.
            let (status, body) = call(state.clone(), "GET", "/active_work", None, headers).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(
                active_work_ids(&body).contains(work.id()),
                operator,
                "GET /active_work {headers:?}"
            );

            let (status, body) =
                call(state.clone(), "GET", "/knowledge/bases", None, headers).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(
                body.contains(&bases.private),
                operator,
                "GET /knowledge/bases {headers:?}"
            );
            let (status, body) = call(
                state.clone(),
                "GET",
                &format!(
                    "/knowledge/bases/{}/page?path=knowledge/x.md",
                    bases.private
                ),
                None,
                headers,
            )
            .await;
            if operator {
                assert_eq!(status, StatusCode::OK, "{body}");
                assert!(body.contains(KB_SENTINEL), "{body}");
            } else {
                assert_eq!(
                    (status, body.as_str()),
                    (StatusCode::FORBIDDEN, KNOWLEDGE_BASE_OUT_OF_REACH),
                    "{headers:?}"
                );
            }
        }

        // The cookie earns nothing at the transcript gate: the read and the
        // delete refuse the served interface exactly as the secret alone.
        for method in ["GET", "DELETE"] {
            let uri = format!("/sessions/{}", private.id());
            let (status, body) = call(state.clone(), method, &uri, None, &served).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::FORBIDDEN, SESSION_OUT_OF_REACH),
                "{method} {uri} with the served cookie"
            );
        }
        assert!(
            state
                .session_manager()
                .get_session(private.id(), false)
                .await
                .is_ok(),
            "the served cookie deleted a private chat"
        );

        // …nor at the cancel, which names ONE chat's work: the interface is
        // listed the private chat's work and cannot stop it, as it is listed the
        // private chat and cannot open or delete it.
        let (status, body) = call(
            state.clone(),
            "POST",
            &format!("/active_work/{}/cancel", work.id()),
            None,
            &served,
        )
        .await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::FORBIDDEN, SESSION_OUT_OF_REACH),
            "POST /active_work/{{id}}/cancel with the served cookie"
        );
        assert!(
            !work.stopped(),
            "the served cookie stopped a private chat's work"
        );
    }

    /// One sidebar page, as the route's own clients take it: `cursor` passed
    /// back unchanged, never computed.
    async fn sidebar_page(
        state: &Arc<AppState>,
        limit: u32,
        cursor: Option<&str>,
        headers: &[(&str, &str)],
    ) -> serde_json::Value {
        // The cursor is base64url without padding, so every byte of it is
        // already safe in a query string — no escaping, and a client that had to
        // escape it would be a client that had parsed it.
        let uri = match cursor {
            Some(cursor) => format!("/sessions/sidebar?limit={limit}&cursor={cursor}"),
            None => format!("/sessions/sidebar?limit={limit}"),
        };
        let (status, body) = call(state.clone(), "GET", &uri, None, headers).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    fn page_ids(page: &serde_json::Value) -> Vec<String> {
        page["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_string())
            .collect()
    }

    /// Every id the sidebar hands this caller, walking `next_cursor` to the end.
    async fn sidebar_ids(
        state: &Arc<AppState>,
        limit: u32,
        headers: &[(&str, &str)],
    ) -> Vec<String> {
        sidebar_ids_from(state, limit, None, headers).await
    }

    /// [`sidebar_ids`], starting from a continuation value the route issued
    /// (`Some`) rather than from the top (`None`).
    async fn sidebar_ids_from(
        state: &Arc<AppState>,
        limit: u32,
        start: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Vec<String> {
        let mut ids = Vec::new();
        let mut cursor: Option<String> = start.map(str::to_owned);
        for _ in 0..10_000 {
            let page = sidebar_page(state, limit, cursor.as_deref(), headers).await;
            ids.extend(page_ids(&page));
            if page["has_more"] != serde_json::Value::Bool(true) {
                return ids;
            }
            cursor = Some(
                page["next_cursor"]
                    .as_str()
                    .expect("has_more without next_cursor")
                    .to_string(),
            );
        }
        panic!("the sidebar never reported its last page");
    }

    /// Walk the sidebar from the top, one row per page, until the row is one of
    /// `seeded`; return that chat and the continuation value its page carried.
    ///
    /// ⚠ **Why walk instead of reading page 1.** The head of this listing is the
    /// newest visible chat in the ONE store this binary shares, and tests
    /// elsewhere in the binary that are not `#[serial]` write chats into that
    /// store while a serial test runs (`routes::reply`'s
    /// `reply_streams_the_turn_and_an_observer_sees_the_same_frames`, for one,
    /// creates a chat and posts a turn to it). So page 1's row, and the value
    /// issued after it, may be a sibling's, and it moves when the sibling
    /// writes. The value issued after a row this test seeded is that row's own
    /// sort key, and only the test that seeded it writes it.
    async fn walk_to_first_seeded(
        state: &Arc<AppState>,
        seeded: &[&str],
        headers: &[(&str, &str)],
    ) -> (String, serde_json::Value) {
        let mut cursor: Option<String> = None;
        for _ in 0..10_000 {
            let page = sidebar_page(state, 1, cursor.as_deref(), headers).await;
            if let Some(id) = page_ids(&page)
                .into_iter()
                .find(|id| seeded.contains(&id.as_str()))
            {
                return (id, page["next_cursor"].clone());
            }
            assert_eq!(
                page["has_more"],
                serde_json::Value::Bool(true),
                "the sidebar ended without reaching any of {seeded:?}"
            );
            cursor = Some(
                page["next_cursor"]
                    .as_str()
                    .expect("has_more without next_cursor")
                    .to_string(),
            );
        }
        panic!("the sidebar never reached any of {seeded:?}");
    }

    /// **The count oracle, as a named regression test** (adversarial security
    /// review 2026-09-12, HIGH). This is the test that would have caught it.
    ///
    /// The sidebar filters its rows for a caller that may not open a private
    /// chat, and it used to resume the next page from the position it had
    /// reached in the UNFILTERED ordering. So the continuation value counted the
    /// rows it had hidden: ask for the same page twice with N private chats
    /// created in between and the value moves by exactly N. `updated_at` is
    /// stamped on every token written in this tree, so a private chat merely
    /// *running a turn* moves it — which turns a listing into a live activity
    /// monitor on chats the singular read refuses outright.
    ///
    /// Two assertions, and the first is the one that fails on the old code:
    ///
    /// 1. the continuation value does not move when hidden chats appear; and
    /// 2. the value still reaches the same visible rows across that churn — a
    ///    position-based resume does not, because the position it was given now
    ///    points at a different row.
    ///
    /// Both are taken at the first chat THIS test seeded, never at whatever
    /// heads the listing. When nothing newer is visible that chat is the head
    /// and this is page 1, exactly as before — which held in 5 of 5 runs of
    /// `routes::session_reach` alone (measured 2026-09-21), where every test
    /// that seeds a chat into the shared store is `#[serial]`.
    ///
    /// ⚠ It used to read page 1 and retry when the head's id changed, which
    /// left the premise to the non-serial tests elsewhere in this binary (see
    /// [`walk_to_first_seeded`]). Measured 2026-09-21: against the unchanged
    /// route, a stand-in sibling that kept writing to its own public chat held
    /// the head's id still while its `updated_at` moved, so the continuation
    /// value moved with it and the test failed with the count-oracle message
    /// in 5 of 5 runs; a stand-in that kept creating public chats moved the
    /// head under all three attempts, 5 of 5. Nor was that only a stand-in's
    /// doing: in 15 runs of the whole `--lib` binary under load (same day), the
    /// old test found a sibling's chat at the head in 6 of its 16 attempts. Its
    /// retry absorbed one of them, and the other five passed only because that
    /// chat did not move while the test waited.
    ///
    /// The sleep is load-bearing: `updated_at` is `datetime('now')`, one-second
    /// granularity, so without it the seeded rows tie and SQLite breaks the tie
    /// by `id ASC` — a TEXT comparison, so unless the ids change width the later
    /// private rows sort *below* the visible ones and leave the old code's value
    /// accidentally unmoved. That premise is asserted, not assumed.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_sidebar_continuation_value_is_not_a_count_of_the_chats_it_hid() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();

        // Two visible rows. Which of them sorts first does not matter — only
        // that the pair is stable across the churn below, which it is, because
        // nothing but this test writes them.
        let visible_a = seed_chat(
            &state,
            "count-oracle visible A (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let visible_b = seed_chat(
            &state,
            "count-oracle visible B (test fixture)",
            SessionClassification::Public,
        )
        .await;
        let visible = [visible_a.id(), visible_b.id()];

        // "Secret only" — the caller AR-11 measured, and the one this gate
        // answers as a public model.
        let secret_only: &[(&str, &str)] = &[];
        const HIDDEN: usize = 3;

        let (first, token_before) = walk_to_first_seeded(&state, &visible, secret_only).await;
        let other = *visible.iter().find(|id| **id != first).unwrap();
        let token_before = token_before
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "{other} was seeded to sort after {first}, yet that page reported no next page"
                )
            })
            .to_string();
        let reached_before = seeded_ids_from(&state, &token_before, &visible, secret_only).await;
        assert_eq!(
            reached_before,
            [other.to_string()],
            "premise: the value issued after {first} reaches {other} and nothing else this test \
             seeded"
        );

        // Now the hidden rows, stamped into a strictly later second so they
        // sort above both visible ones.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let mut hidden = Vec::new();
        for i in 0..HIDDEN {
            hidden.push(
                seed_private_chat(&state, &format!("count-oracle hidden {i} (test fixture)")).await,
            );
        }
        let seeded: Vec<&str> = visible
            .iter()
            .copied()
            .chain(hidden.iter().map(SeededChat::id))
            .collect();

        // The premise, measured: the person at the keyboard, who is shown
        // private chats, meets a hidden one before either visible one. Were the
        // hidden rows below the boundary, the old code's value would not move
        // and assertion 1 would pass on the very bug it exists to catch.
        let (first_for_the_person, _) = walk_to_first_seeded(&state, &seeded, &[PROOF]).await;
        assert!(
            hidden.iter().any(|chat| chat.id() == first_for_the_person),
            "premise: the {HIDDEN} private chats must sort above both visible ones, but the \
             person's sidebar reached {first_for_the_person} first"
        );

        let (first_after, token_after) = walk_to_first_seeded(&state, &visible, secret_only).await;
        assert_eq!(
            first_after, first,
            "premise: nothing but this test writes the two visible chats, so which of them sorts \
             first cannot change"
        );
        assert_eq!(
            token_after.as_str(),
            Some(token_before.as_str()),
            "the continuation value moved when {HIDDEN} private chats were created. Its \
             displacement IS their count, and because `updated_at` is stamped on every token \
             written, polling this route reports when a private chat is running."
        );

        // …and the value the caller was given still walks to the same row,
        // which a position into the unfiltered ordering no longer does once
        // that ordering has shifted underneath it.
        assert_eq!(
            seeded_ids_from(&state, &token_before, &seeded, secret_only).await,
            reached_before,
            "the same continuation value reached a different visible row after private chats \
             were created"
        );
    }

    /// Of `seeded`, the chats the sidebar hands this caller from `cursor` to the
    /// end, in the order it hands them. Every other chat in the shared store is
    /// dropped, so what a sibling test writes meanwhile cannot enter the answer.
    async fn seeded_ids_from(
        state: &Arc<AppState>,
        cursor: &str,
        seeded: &[&str],
        headers: &[(&str, &str)],
    ) -> Vec<String> {
        sidebar_ids_from(state, 50, Some(cursor), headers)
            .await
            .into_iter()
            .filter(|id| seeded.contains(&id.as_str()))
            .collect()
    }

    /// One page of `GET /sessions?limit=`: the full listing a page at a time
    /// (V1-R3-2, History's first paint). Same shape of helper as [`sidebar_page`].
    async fn full_listing_page(
        state: &Arc<AppState>,
        limit: u32,
        cursor: Option<&str>,
        headers: &[(&str, &str)],
    ) -> serde_json::Value {
        let uri = match cursor {
            Some(cursor) => format!("/sessions?limit={limit}&cursor={cursor}"),
            None => format!("/sessions?limit={limit}"),
        };
        let (status, body) = call(state.clone(), "GET", &uri, None, headers).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    /// **The paged full listing admits a caller exactly what the sidebar admits.**
    /// `GET /sessions?limit=` hands History the same rows `GET /sessions/sidebar`
    /// hands the sidebar, with more columns, and it must not be a second place
    /// where a private chat can leave the database for a caller that may not open
    /// it, or a second continuation value that counts what was hidden.
    ///
    /// Walked in lockstep, page for page, for the caller that holds only the
    /// secret and for the person at the keyboard: the two routes must return the
    /// same ids and the same `next_cursor` at every step. Three private chats are
    /// seeded above a public one, so the secret-only walk differs from the
    /// person's, and the equality is a statement about a filter doing work.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn the_paged_full_listing_admits_a_caller_what_the_sidebar_admits() {
        install_test_user_action_key();
        let state = AppState::new().await.unwrap();

        let public = seed_chat(
            &state,
            "paged listing public (test fixture)",
            SessionClassification::Public,
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let mut hidden = Vec::new();
        for i in 0..3 {
            hidden.push(
                seed_private_chat(&state, &format!("paged listing hidden {i} (test fixture)"))
                    .await,
            );
        }
        let seeded_public = public.id().to_string();
        let seeded_hidden: Vec<&str> = hidden.iter().map(SeededChat::id).collect();

        let secret_only: &[(&str, &str)] = &[];
        for (label, headers, sees_private) in [
            ("secret only", secret_only, false),
            ("the person", &[PROOF][..], true),
        ] {
            let mut cursor: Option<String> = None;
            let mut reached_public = false;
            let mut reached_hidden = 0;
            let mut finished = false;
            for step in 0..60 {
                let sidebar = sidebar_page(&state, 100, cursor.as_deref(), headers).await;
                let full = full_listing_page(&state, 100, cursor.as_deref(), headers).await;
                assert_eq!(
                    page_ids(&full),
                    page_ids(&sidebar),
                    "{label}, page {step}: the two listings admitted different chats"
                );
                assert_eq!(
                    full["has_more"], sidebar["has_more"],
                    "{label}, page {step}: has_more differs"
                );
                assert_eq!(
                    full["next_cursor"], sidebar["next_cursor"],
                    "{label}, page {step}: the continuation values differ"
                );
                let ids = page_ids(&full);
                reached_public |= ids.contains(&seeded_public);
                reached_hidden += seeded_hidden
                    .iter()
                    .filter(|id| ids.iter().any(|seen| seen == **id))
                    .count();
                match full["next_cursor"].as_str() {
                    Some(next) => cursor = Some(next.to_string()),
                    None => {
                        finished = true;
                        break;
                    }
                }
            }
            // A store longer than the walk is not a failure of the equality above.
            if finished {
                assert!(reached_public, "{label}: the public chat was not listed");
                assert_eq!(
                    reached_hidden,
                    if sees_private { seeded_hidden.len() } else { 0 },
                    "{label}: the private chats were listed wrongly"
                );
            }
        }
    }

    /// A private chat with no message at all — `/workflows/create` answers such
    /// a chat before it builds an agent.
    async fn seed_private_chat_without_messages(state: &Arc<AppState>, label: &str) -> SeededChat {
        let manager = state.session_manager();
        let session = manager
            .create_session(
                PathBuf::from("/tmp/task58_session_reach"),
                label.to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        manager
            .update(&session.id)
            .provider_name("versa_azure")
            .model_config(ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
        SeededChat {
            state: state.clone(),
            id: session.id,
        }
    }

    /// A private subagent registered as still initializing: its tool routes,
    /// once admitted, answer 424 without building an agent.
    struct QueuedChild {
        chat: SeededChat,
        handle: Arc<biorouter::agents::subagent_handle::BackgroundSubagent>,
    }

    impl Drop for QueuedChild {
        fn drop(&mut self) {
            self.handle
                .complete(biorouter::agents::SubagentResult::from_error(
                    "QA M2 queued-child fixture cleaned up",
                ));
        }
    }

    async fn seed_queued_private_child(state: &Arc<AppState>) -> QueuedChild {
        let manager = state.session_manager();
        let session = manager
            .create_session(
                PathBuf::from("/tmp/task58_session_reach"),
                "QA M2 queued child (test fixture)".to_string(),
                SessionType::SubAgent,
            )
            .await
            .unwrap();
        manager
            .update(&session.id)
            .provider_name("versa_azure")
            .model_config(ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register_initializing(
            "qa-m2-parent",
            session.id.clone(),
            "QA M2 queued child",
            tokio_util::sync::CancellationToken::new(),
        );
        QueuedChild {
            chat: SeededChat {
                state: state.clone(),
                id: session.id,
            },
            handle,
        }
    }

    /// `DELETE /knowledge/bases/{id}` through the real router tree, with the
    /// proof — as the Knowledge view sends it.
    async fn delete_knowledge_base(state: Arc<AppState>, kb_id: &str) -> (StatusCode, String) {
        let app = crate::routes::configure(state, "task-58-secret".to_string());
        let res = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/knowledge/bases/{kb_id}"))
                    .header("X-User-Action", TEST_USER_ACTION_KEY)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn selection_json(body: &str) -> serde_json::Value {
        serde_json::from_str(body).unwrap_or_else(|_| panic!("not a selection: {body}"))
    }

    /// QA 2026-09-10 F14, the daemon's half, end to end through the real router,
    /// the reach gate and a PRIVATE chat — the configuration every chat on a
    /// UCSF install is in.
    ///
    /// QA read the blank `.active-kb` it found after deleting the primary as
    /// "the daemon does not repair the selection". The blank IS the repair for a
    /// delete (D2 in `docs/knowledge-base/multi-kb-implementation-plan.md`):
    /// hiding promotes to the next base, deleting clears to the explicit
    /// no-primary, and a chat that merely inherited keeps inheriting. What this
    /// pins is the rest of the contract the Knowledge view now relies on instead
    /// of re-deriving it: nothing is left pointing at the deleted base, in any
    /// scope, and the person at the keyboard can choose again — for a private
    /// chat — and have it stick.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn deleting_the_primary_leaves_no_pointer_at_it_and_the_user_can_choose_again() {
        use biorouter_mcp::knowledge::service::PrimaryUpdate;

        install_test_user_action_key();
        // A throwaway knowledge root: this test creates bases and moves
        // pointers, which it must never do in a real one.
        let knowledge_root = tempfile::tempdir().unwrap();
        let state = AppState::new_with_knowledge_root(knowledge_root.path().to_path_buf())
            .await
            .unwrap();
        let svc = state.knowledge_service.clone();
        let pinning = seed_private_chat(&state, "F14 pinning chat (test fixture)").await;
        let inheriting = seed_private_chat(&state, "F14 inheriting chat (test fixture)").await;
        svc.create_base("soul", "Soul", None).unwrap();
        svc.create_base("doomed", "Doomed", None).unwrap();

        // The machine default names the base about to go, so the inheriting
        // chat shows it as its primary too; the other chat pins it itself — as
        // the person does, with the proof, through the gate.
        svc.set_selection(None, None, PrimaryUpdate::Set("doomed"))
            .unwrap();
        let (status, body) = post_knowledge_active(
            state.clone(),
            serde_json::json!({ "session_id": pinning.id(), "primary_kb": "doomed" }),
            Some(TEST_USER_ACTION_KEY),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for chat in [pinning.id(), inheriting.id()] {
            let (status, body) =
                get_knowledge_active(state.clone(), chat, Some(TEST_USER_ACTION_KEY)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(selection_json(&body)["primary_kb"], "doomed", "{body}");
        }

        let (status, body) = delete_knowledge_base(state.clone(), "doomed").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        // No scope reports the deleted base, as primary or as a member…
        for chat in [pinning.id(), inheriting.id()] {
            let (status, body) =
                get_knowledge_active(state.clone(), chat, Some(TEST_USER_ACTION_KEY)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let selection = selection_json(&body);
            assert!(selection["primary_kb"].is_null(), "{body}");
            assert_eq!(selection["kb_ids"], serde_json::json!(["soul"]), "{body}");
        }
        let machine = svc.selection(None).unwrap();
        assert_eq!(machine.primary_kb, None);

        // …and none is left STORING it. The two pointers that named it are the
        // explicit no-primary — a blank file, which must not fall back to Soul —
        // and the chat that only inherited was left inheriting: no file of its
        // own was invented for it.
        let active_kb = std::fs::read_to_string(knowledge_root.path().join(".active-kb")).unwrap();
        assert_eq!(
            active_kb.trim(),
            "",
            "the machine pointer still names something"
        );
        let sessions = knowledge_root.path().join(".active-kb-sessions");
        let stored: Vec<String> = std::fs::read_dir(&sessions)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(
            stored,
            vec![String::new()],
            "exactly one chat pinned the base, and its pointer must now be blank"
        );
        assert_eq!(svc.get_primary_for_session(inheriting.id()).unwrap(), None);

        // The person chooses again — for a PRIVATE chat, which needs the proof —
        // and it sticks: in the answer, in a fresh read, and on disk.
        let (status, body) = post_knowledge_active(
            state.clone(),
            serde_json::json!({ "session_id": inheriting.id(), "primary_kb": "soul" }),
            Some(TEST_USER_ACTION_KEY),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(selection_json(&body)["primary_kb"], "soul", "{body}");
        let (status, body) =
            get_knowledge_active(state.clone(), inheriting.id(), Some(TEST_USER_ACTION_KEY)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(selection_json(&body)["primary_kb"], "soul", "{body}");
        assert_eq!(
            svc.get_primary_for_session(inheriting.id())
                .unwrap()
                .as_deref(),
            Some("soul")
        );

        // The same write without the proof is still refused, and moves nothing.
        let (status, _) = post_knowledge_active(
            state.clone(),
            serde_json::json!({ "session_id": pinning.id(), "primary_kb": "soul" }),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(svc.get_primary_for_session(pinning.id()).unwrap(), None);
    }
}
