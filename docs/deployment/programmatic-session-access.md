# Reaching a private chat from a script

> **What this is.** How a program — a monitoring dashboard, a CI job, a shell script, an agent
> running in a terminal — reads or follows a **private** Biorouter conversation over the daemon's
> HTTP API, using the `X-Caller-Provider` header.
> **Status:** Current.
> **Audience:** operators and developers writing automation against a running `biorouterd`.

Biorouter classifies every conversation by the sensitivity of what it has touched. A conversation
that has run against a private model — one your institution hosts, or one running on the machine
itself — is marked private for the rest of its life, and the daemon refuses to hand it to a caller
whose own capability does not cover it. Holding the daemon's secret key is not enough, and that is
deliberate: [privacy tiers](../security/privacy-tiers.md) exist precisely so that a component with
the secret cannot launder a private transcript into a public model.

That rule has a consequence people meet as a bug. A script that is *already* running under a
private model — a dashboard watching a UCSF-hosted run, a CI job driving `versa_azure` — has the
capability the daemon is asking for, and gets a `403` anyway, because nothing on the request says
so. The fix is one header. This page is that header.

If you want the interface in a browser rather than the API, read
[Reaching Biorouter from a browser](browser-access.md) instead.

---

## The short version

```bash
curl -H "X-Secret-Key: $SECRET" \
     -H "X-Caller-Provider: versa_azure" \
     "http://127.0.0.1:$PORT/sessions/$SESSION_ID"
```

Without the second header that call returns `403`. With it, it returns the transcript — provided
`versa_azure` really is a private-tier provider on the daemon you are calling.

## What the header is

`X-Caller-Provider` states **the provider the calling program is itself running under**. It carries
a provider *name*, exactly as it is spelled in `config.yaml` — `versa_azure`, `versa_bedrock`,
`ollama`, `llamacpp` — and never a tier.

The daemon resolves that name against **its own** installed provider registry and takes the tier
from there. A caller does not get to say how sensitive it is; it says what it is running, and the
daemon decides what that means. The rule then applied is the one the whole feature states:

> the caller's capability must be at least the target conversation's classification.

That is the same rule the agent's tool surface applies to a conversation read, and the same rule the
bind gate applies when a session changes model. Reaching a private chat over HTTP is not a special
case with its own logic — it is that rule, stated on a request.

The header is read by
[`crates/biorouter-server/src/routes/session_reach.rs`](../../crates/biorouter-server/src/routes/session_reach.rs);
`biorouter session watch`, `send` and `attach` already send it, which is why those commands reach a
private chat from a terminal that can never prove a human is present. So does the browser interface
`biorouter serve` serves, naming the model the host was configured with
([SD-12](serve-decisions.md#sd-12--a-new-chat-starts-on-the-operators-model-without-a-proof-and-nothing-else-does)):
a browser, like a terminal, can never carry the proof, and runs the model its host chose.

## What the header is *not*

**It is not authentication, and it must not be described as one.** A caller that holds the daemon's
secret key can spell any installed provider's name here. That is not a hole this header opens — the
daemon has no principal at all, so such a caller already reaches every public session it can name,
which is the open residual tracked as
[issue #47](https://github.com/BaranziniLab/biorouter/issues/47). What the header buys is that the
gate can *express* the correct rule instead of the proxy it used to enforce (proof-of-a-human),
which got the answer backwards in both directions: a terminal running an institutional model was
refused, while the desktop app was admitted for the same chat while running a public one.

**It is not a way to raise or lower a tier.** Reaching a chat and *reclassifying* one are separate
decisions. Raising a session's classification, declassifying it, and binding a private model to a
chat all still require proof that the person at the keyboard acted (`X-User-Action`), and no header
changes that. A capability is a fact about a model; neither of those is a decision a model may make.
The one bind that needs no proof is not a header's doing either: on a daemon with no user-action
key, a **new** chat starts on the model the operator configured, private or not, because choosing
it with `biorouter configure` was the decision
([SD-12](serve-decisions.md#sd-12--a-new-chat-starts-on-the-operators-model-without-a-proof-and-nothing-else-does)).

**It is not a per-request opt-out.** There is no header that turns the gate off. The only
machine-wide switch is the privacy master switch, which lives in its own record beside
`config.yaml` and is not an environment variable.

## The fail-safe fallback

Anything the daemon cannot positively resolve to a private provider is treated as **public** — the
refusing side:

| Header value | Resolves to | Result against a private chat |
|---|---|---|
| `versa_azure`, `versa_bedrock`, `ollama`, `llamacpp` | Private | `200` |
| `anthropic`, `openai`, `claude_code`, … | Public | `403` |
| `private` (a *tier*, not a provider) | Public | `403` |
| A name this install does not publish | Public | `403` |
| Empty or whitespace | Public | `403` |
| Header absent | Public | `403` |

Two consequences worth internalising. A **typo fails closed** — it does not error, it silently
resolves public and you get the same `403` as before, so check the spelling against
`GET /config/providers` before assuming the gate is broken. And every client written before the
header existed keeps working unchanged, because "absent" and "public" are the same answer.

One caveat: the tier resolved is the provider's **declared** tier, not a live instance's. An
`ollama` re-pointed off the machine with `OLLAMA_HOST` still declares Private, and so does
`ollama` serving a cloud model (a `-cloud` tag), which the live instance classifies Public because
Ollama forwards it to ollama.com. That residual is inherited from how every other surface reasons
about provider tiers, not introduced here.

## Recipes

Set these once:

```bash
export SECRET="$BIOROUTER_SERVER__SECRET_KEY"
export BASE="http://127.0.0.1:8791"
export SESSION="20260904_1"
export CALLER="versa_azure"
```

### Read the transcript as JSON

```bash
curl -s -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" "$BASE/sessions/$SESSION"
```

### Follow a run live over SSE

`GET /sessions/{id}/events` opens with a snapshot of the whole stored conversation and then tails
it, so a monitor attaching mid-run sees everything that came before:

```bash
curl -sN -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" "$BASE/sessions/$SESSION/events"
```

Frames arrive as `data: {...}` lines. `TurnStarted` opens a turn, `Message` carries streamed
content and token counts, `Finish` closes it, and `Error` reports a failure. A minimal monitor:

```bash
curl -sN -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" \
     "$BASE/sessions/$SESSION/events" \
| while IFS= read -r line; do
    case "$line" in
      data:*) printf '%s\n' "${line#data: }" | jq -r 'select(.type) | "\(.type) \(.turn_id // "")"' ;;
    esac
  done
```

### Drive the run as well as watch it

`POST /reply` is gated by the same rule, so a script that starts a turn in a private chat needs the
header too — not only the one that watches it. Since 1.96.1 the same holds for a chat that is not
marked private yet but whose next turn would run on a private model: a chat you started or switched
onto one and have not used, or one with no model of its own on a machine whose default is private.
That model's first turn is what marks the chat private, so starting it needs the same header as a
chat that is already marked. A refusal comes before anything is written or sent:

```bash
curl -sN -H "Content-Type: application/json" \
        -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" \
        -X POST "$BASE/reply" --data @turn.json
```

### Export the transcript, or pull a diagnostics bundle

```bash
curl -s  -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" "$BASE/sessions/$SESSION/export"
curl -sL -H "X-Secret-Key: $SECRET" -H "X-Caller-Provider: $CALLER" "$BASE/diagnostics/$SESSION" -o bundle.zip
```

## Which routes honour the header

These consult the reach gate, so the header is what admits a private chat on each of them. Every
one of them resolves the target's tier **before** it touches the session, so a refusal cannot leak
"this chat is busy" or "no such extension" as a side channel.

| Route | What it reaches |
|---|---|
| `GET /sessions/{id}` | The transcript. |
| `GET /sessions/{id}/export` | The same transcript, as a download. |
| `GET /sessions/{id}/events` | The same transcript plus a live tail (SSE). |
| `GET /diagnostics/{id}` | A zip with this session's logs and, for a public chat, the same transcript. For a private chat the header gets you the zip without the transcript and the request logs, and `collection-notes.txt` in it says so. The desktop app, which sends the person's proof, gets all of it, and so does [`biorouter session diagnostics`](../cli/command-reference.md#session-diagnostics-options) on a private model and after the computer's sign-in. |
| `POST /reply` | Runs an agent turn, with tools, in the named session. A new turn is judged by the model it would run on as well as by the chat's mark. Attaching to a turn that is already known is a read and is judged by the mark alone. The rule is asked again as the turn is streamed, as `GET /sessions/{id}/events` asks it, so the stream ends if the chat becomes one the caller cannot open. |
| `POST /agent/continuation/recover` | Resumes a parked continuation. |
| `POST /agent/resume` · `restart` · `stop` | Lifecycle control of the session's agent. |
| `POST /agent/cancel` · `POST /agent/continuation/abandon` · `recover` | Stops or settles the session's running turn — **on a daemon that holds no user-action key only**, such as `biorouter serve` or a hand-run `biorouterd` ([SD-11](serve-decisions.md#sd-11--stop-works-on-a-daemon-with-no-key-steering-does-not-and-a-subagents-tab-stays-the-persons)). There they admit exactly the callers `POST /agent/stop` admits, a subagent's session excepted. `POST /interrupt` is **not** among them: it takes the proof on either kind of daemon, because injecting text into a turn already running is the one thing no other route on a keyless daemon can do. |
| `POST /agent/update_provider` | Rebinds the model (also needs `X-User-Action` to raise a tier). |
| `POST /agent/update_from_session` | Adopts another session's provider configuration. |
| `POST /agent/update_working_dir` | Repoints the session at a directory. |
| `POST /agent/add_extension` · `remove_extension` | Attaches or detaches tools. |
| `GET`/`POST /knowledge/active` | Reads or repoints the session's knowledge bases. |
| `DELETE /sessions/{id}` | Deletes the chat. Ungated until 2026-09-10, when QA deleted a private chat the read refused (F0). |
| `PUT /sessions/{id}/name` · `PUT /sessions/{id}/user_workflow_values` | Renames the chat; rewrites its workflow values and re-applies the workflow. |
| `POST /sessions/{id}/edit_message` with `editType: edit` | Truncates the chat's history in place. (`diverge` keeps its stricter gate: see below.) |
| `GET /sessions/{id}/extensions` · `GET /sessions/{id}/usage` | The chat's enabled extensions, and its per-model token counts. |
| `GET /agent/computer_use/status` · `POST /agent/computer_use/revoke` | Whether the chat holds a live Biorouter Copilot grant, and the withdrawal of one. Approving a grant does not: see below. |
| `GET /agent/tools` · `GET /agent/callable_tool_count`, naming a `session_id` | The chat's tool surface. Both build an agent for the chat, so both are gated before that happens. |
| `POST /workflows/create` | A workflow a model writes from the chat's whole transcript. |
| `POST /skills/session` | The chat's per-chat skill overrides. |
| `POST /knowledge/bases/{id}/ingest-conversation` | Every chat the request names, each checked before any transcript is read. |
| `POST /active_work/{id}/cancel` | Stops one chat's running work: a shell command, a subagent, a detached turn or a scheduled run. The id names the work, not the chat, so the daemon looks up the chat that owns it and applies this gate to that chat before anything stops. |
| `POST /schedule/{id}/kill` | Stops a schedule's run. Reaches the SAME kill as the row above by the schedule id instead of the work handle, so leaving it open made that row bypassable by a one-word change of URL. The run is resolved to its chat and gated on it, and the stop is checked against the run it was authorized against — a schedule that has started a different run since is refused, not stopped. |
| `GET /schedule/{id}/inspect` | Names the chat a schedule is running in, and when the run started. Gated on that chat; a private chat's run, an idle schedule and an absent one answer alike. |
| `POST /agent/cancel` · `POST /agent/continuation/abandon` · `recover` | Stops or settles the session's running turn — **on a daemon that holds no user-action key only**, such as `biorouter serve` or a hand-run `biorouterd` ([SD-11](serve-decisions.md#sd-11--stop-works-on-a-daemon-with-no-key-steering-does-not-and-a-subagents-tab-stays-the-persons)). There they admit exactly the callers `POST /agent/stop` admits, a subagent's session excepted. `POST /interrupt` is **not** among them: it takes the proof on either kind of daemon, because injecting text into a turn already running is the one thing no other route on a keyless daemon can do. |

Each of these refuses a caller exactly as `GET /sessions/{id}` does, with the same status and the
same words, and answers a chat that does not exist the same way. Deleting, renaming or editing a
chat is never easier than reading it, and neither is stopping its work.

**Schedules apply the rule to their work.** A schedule is not a chat and has no tier of its own.
Its work is private when a chat it names is private, which is the chat it was created from (its
runs use that chat's model) or the chat it is running in. Its work is also private when the model
its runs use is private: the creating chat's model, or the configured default when there is no
creating chat. A run starts a new chat on that model with nobody present, which is why this counts
as reaching private work. On a daemon holding a user-action key, `POST /agent/start` refuses that
same caller a new chat on a private default. These routes take the header, or the proof, before
changing private work:

| Route | What it does |
|---|---|
| `POST /schedule/create` | Makes a schedule. The new schedule names no chat, so it is private work exactly when the configured default model is private. |
| `POST /schedule/{id}/run_now` | Starts a run now, in a new chat on the schedule's model, and answers with that chat's id. |
| `POST /schedule/{id}/pause` · `/unpause` | Stops or resumes the schedule's future runs. |
| `PUT /schedule/{id}` | Changes when it runs. Answers with the job as `GET /schedule/list` shows it to the caller. |
| `DELETE /schedule/delete/{id}` | Removes the schedule and the workflow copy it keeps. |
| `POST /workflows/schedule` | Adds, re-times or removes the schedule of a saved workflow, through the same scheduler. |

A refused request gets `403` with a schedule-worded twin of the chat refusal, and nothing is run or
changed. An id that names no schedule gets the same `403`. A caller the gate admits is told the
truth, which for an unknown id is `404`. A schedule doing **public** work (it names no private chat
and its runs use a public model) stays open to any holder of the secret, as a public chat does. On
an install configured with a public model, that covers every schedule not created from a private
chat. `biorouter schedule add`, `remove` and `run-now` state the terminal's configured provider,
so they pass on an install configured with a private model.

**A run is held to whoever set it going.** The gate judges the model a schedule's runs use at the
moment of the request, but a run works out its model again when it starts. If the chat a schedule
was created from is deleted, or stops recording a provider, the run falls back to the configured
default. So each schedule records whether whoever set it going could reach private work
(`armed_with_private_reach` in `schedule.json` and in `GET /schedule/list`):

| Who set it going | What is recorded |
|---|---|
| A request that creates, re-times or resumes a schedule, or schedules a saved workflow | `true` if the caller could reach private work (the proof, or a stated private model), otherwise `false` |
| `/loop`, `/schedule`, or the `manage_schedule` tool's `create` | `true` if the chat it was made in runs a private model, otherwise nothing |
| `/schedule resume` in a chat | `true` if that chat runs a private model, otherwise nothing (the earlier record stays) |
| The `manage_schedule` tool's `unpause`, allowed by the person on its card | `true` |
| `biorouter schedule add` with no daemon, the daily meditation, any row from before 1.90.5 | nothing |

A run whose model turns out to be private is not started in two cases. It creates no chat, and the
schedule's `last_error` says why.

- The schedule records `false`: a caller that could reach only public work set it going.
- The schedule records nothing, and the chat it was made from no longer gives a model (deleted,
  unreadable, or recording none), so the private default would stand in for that chat's model.
  Deleting a public chat needs nothing but the secret, so this case needs no request to the
  schedule at all.

The other direction is held too, since 1.96.1. A schedule that belongs to private work is not run on
a public model unless the person decided so on the Scheduler page, after a run was refused for it: by
pausing the schedule and resuming it there, or by saving it with **Edit** where that dialog can show
its time. A program cannot record that decision: it takes the user-action proof, and a stated private
model is not enough. What counts as private work, and the way out, are in
[Which model a run uses](../workflows/scheduled-jobs.md#which-model-a-run-uses).

Otherwise the run starts as it always has: a schedule that names no chat runs on the configured
default, and one whose creating chat still records a model runs on that model. To run a schedule
refused for a private model, the person resumes or re-saves it in the desktop app, or a program on
a private model does the same through these routes. `POST /schedule/{id}/run_now`, and a `manage_schedule` `run_now` the
person allowed on its card, hold the one run they start to their own caller and record nothing on
the schedule.

Before 1.90.5, a caller holding only the secret could delete the public chat a `/loop` or
`manage_schedule` schedule was made in, and the next tick started a new chat on a private default
with nobody present. The first repair of this recorded a standing only for schedules set going over
HTTP, and independent QA reproduced the chain on it with one `DELETE /sessions/<that chat>`.

A refused run is not a run. It does not count toward a `/loop`'s run limit, so a loop whose runs
are all refused is not stopped for having used up its runs. Until 1.90.5 each refused tick counted,
and independent QA watched a loop's `run_count` climb 0, 1, 2 on refusals alone.

**The `/schedule` and `/loop` commands follow the same rule, and the chat is the caller.** Typing a
command into a chat is a request made through that chat, and a public chat accepts a message from
anything holding the secret. So a command's standing is the chat it is typed into:

| The chat the command is typed into | What `/schedule remove`, `delete`, `run`, `pause`, `unpause`, `resume` and `/loop stop` may touch |
|---|---|
| Runs a private model | Any schedule. |
| Runs a public model, or has no model | Only a schedule doing public work, by the same definition the routes above use. An id that names no schedule is answered the same way. |

A refused command changes nothing, names only what was typed, and points at the Scheduler in the
desktop app or a chat on a private model. `/loop stop all` stops the loops it may stop and says how
many it left. `/schedule sessions` lists only the runs that chat could be shown, as `GET
/schedule/{id}/sessions` does. `/schedule run` checks whether the run would be refused before it
requests a background run, and says why when it would be. A request acknowledgement does not
claim the asynchronous run has started; its eventual status is shown in the Scheduler. Until 1.90.5 none of these commands checked
anything: QA paused a private chat's schedule by typing `/schedule pause <id>` into a public chat,
one request after `POST /schedule/<id>/pause` refused the same caller.

**Listings and knowledge bases apply the same rule.** They do not refuse a list; they leave out what
the caller could not open:

| Route | What a caller without the header or the proof gets |
|---|---|
| `GET /schedule/list` | **Every** schedule, including idle and paused ones — but with `current_session_id` and `creator_session_id` omitted from any row naming a chat the caller could not open, and `last_attempt` and `last_error` (the model and chat of the last run, and how it failed) omitted when the schedule's work is private or its last run names such a chat. The two recorded decisions, `armed_with_private_reach` and `accepted_public_model`, are omitted for such a schedule too. ⚠ The one listing that REDACTS FIELDS instead of dropping rows, because a schedule is not a chat: it names chats, and an idle one names none, so a row-level rule would empty the Schedules view for every ordinary caller rather than close an association. |
| `GET /sessions`, `GET /sessions/sidebar`, `GET /schedule/{id}/sessions` | The public chats only. A private chat is omitted, never redacted. It is not shown with its title removed. The sidebar still pages cleanly: follow `next_cursor` as returned and do not parse it: it names the last row the page returned, so it is not a position and counts nothing that was left out. |
| Every `/knowledge/bases/{id}…` route: pages, graph, history, location, export, preview, and the writes | A private base is refused with a knowledge-base twin of the chat refusal. A base that does not exist, and a malformed id, get the same refusal. |
| `GET /knowledge/bases`, `GET`/`POST /knowledge/active` | The public bases only. A write to the selection cannot hide, reveal or unpin a base the caller cannot see. |
| `GET /active_work` | The running work of public chats only. Each row carries its chat's `sessionId` and a `title` and `detail` holding the shell command or task prompt, which is the chat's content. A row whose chat is private, or cannot be read, is omitted. So is a row that names no chat at all (see below). |
| `GET /sessions/changes` | Changes to public chats only. Each change carries a chat's provider, model and privacy tier. A change is left out when its chat was private when it changed, is private now, or no longer exists, so a chat that goes private stops showing its earlier public changes at once. Naming a private chat does not make the poll answer sooner when that chat's row moves, so the timing of a poll says nothing about it either. The `revision` a poll answers with still counts every chat's changes, so it reveals how many rows moved on the machine but not which. Until 1.90.5 this route reported any chat a caller named, and every model switch it made. |
| `GET /sessions/running` | The ids of public chats with a turn in flight only. A running private chat, or one the daemon cannot read, is omitted, and an unproven caller's empty answer is identical to "nothing is running", so the omission tells it nothing. `biorouter session list` and `session watch` still report liveness truthfully: they state the terminal's configured provider on every request, so a private-provider install is handed every running id and a public one exactly the chats `GET /sessions` already lists. Until 1.90.4 this route was left unfiltered, and polling it revealed when a private chat's turns started and stopped. |

A browser pointed at `biorouter serve` is a special case of this, described in
[decision SD-10](serve-decisions.md#sd-10--the-served-interface-keeps-its-operators-reach-on-listings-and-knowledge-bases-and-gains-nothing-else).
`GET /active_work` is a listing, so the served interface keeps its operator's reach there. Stopping
one piece of that work names one chat, so it does not.

**Work that names no chat is treated as a private chat's work.** A registry row can be missing its
chat: work registered from outside any chat, or a schedule that has started but not yet opened its
chat. Such a row still carries a command or a prompt from some chat, and nothing says which. So
`GET /active_work` shows it only to a caller that would be shown a private chat, and `POST
/active_work/{id}/cancel` refuses it in the same words as a private chat. A handle that names
nothing is refused the same way, so a refusal does not say whether the work exists. Background
jobs and foreground commands used to register without their chat, so this rule alone would have
hidden every shell command, a public chat's included, from any caller not shown private chats. The
shell now records the chat that ran each command, from the chat id Biorouter's MCP client attaches
to every tool call, which leaves this rule to work that genuinely has no chat.

## What the header does *not* cover

Being explicit about this is the point of listing it. These routes address or expose sessions and do
**not** consult the reach gate. Each is one of three things, and the difference matters:

**Gated by a different, deliberate instrument** — the header is not the mechanism here, and adding
it would be wrong:

| Route | What guards it instead |
|---|---|
| `POST /interrupt` | `X-User-Action` on **every** daemon — steering a turn that is already running is the user's decision, not a capability, and no other route on a keyless daemon reaches into a turn in flight. A keyless daemon's refusal says so in words rather than with an empty `403`. |
| `POST /agent/cancel`, `POST /agent/continuation/abandon` · `recover` | On a daemon that holds a user-action key — the desktop application's — `X-User-Action` and nothing else. A daemon that holds no key cannot check the proof at all, so these routes honour the header there instead (the table above). |
| `POST /sessions/{id}/declassify`, `POST /sessions/{id}/diverge`, `POST /sessions/{id}/edit_message` | `X-User-Action` — these change or copy a classification, which no model may decide. |
| `POST /agent/restart`, `POST /agent/update_working_dir`, on a chat that records no model | Both rebuild the chat's agent, and a chat whose row names no provider takes the configured default. When that default is private, this is the chat's first bind onto a private model, and it follows `POST /agent/start` exactly: `X-User-Action` on a daemon that holds a key, and on a keyless one (`biorouter serve`) only the model the daemon was launched with. A stated private model does not admit it, because choosing a chat's model is a decision rather than a capability. A refusal is `409`, says which of those it was, and changes nothing: the agent is not rebuilt and the directory is not written. A chat that records its own model is not affected. A turn a model injects into such a chat with `workspace_send_prompt` is held to the same rule, and never carries the proof. Until 1.90.5 neither route checked: independent QA restarted a public chat with only the secret, the row gained `versa_azure`, and that chat's `/loop` then ran on it with nobody present. |
| `POST /reset`, `GET /reset/preview` | `X-User-Action` on **every** daemon, whatever the header says. A reset deletes every chat, knowledge base, schedule, skill, extension, workflow or app in the areas it names, private ones included, and the preview counts them all. Destroying the machine's data is a decision rather than a capability, so a stated private provider does not admit it, and a daemon that holds no user-action key, `biorouter serve` among them, refuses it for everyone and says where the control does work. Ungated until 1.90.5: a caller holding only the secret emptied History, a private chat included, while `GET /sessions/{id}` refused that same chat. |
| `POST /agent/cross_affiliation_grant`, `POST /action-required/tool-confirmation` | `X-User-Action`, plus a decision-authority check on the resolving surface. |
| `POST /agent/computer_use/consent` | `X-User-Action`, or `X-Computer-Use-Key` on a daemon started with a Biorouter Copilot approval key (`biorouter serve --computer-use-approval`). Letting a model see and control the desktop is the person's decision, so no capability header admits it; the route applies the reach gate as well, but the header alone is never enough. Ten failed attempts within sixty seconds lock the route for a minute. |
| `POST /knowledge/bases/{id}/ingest-conversation` | Its own Gate G: capability is derived from the model named in the request body, and every selected conversation is checked against it before a transcript is rendered. |
| `POST /agent/call_tool` | Privacy Gate C at the extension-manager dispatch point, plus the uninspected-boundary refusals. |
| `POST /agent/read_resource` | Gate C's sibling at the extension-manager resource read. Like `call_tool` it has no caller identity, so it declares `CallCapability::public_enforced()` rather than sampling the named session: naming a private chat buys nothing, and a private extension is refused with `403`. |

For a tool permission, keep the card's opaque `id` together with the chat that showed it.
When the person chooses `allow_once` or `deny`, send that `id` and the chat's `sessionId`
to `POST /action-required/tool-confirmation`. For a session grant, offer `allow_session`
only if the tool card includes `sessionApprovalToken`, and send that token in the `id`
field for that choice. The provider's call ID still pairs the tool request with its
response. It cannot identify the permission prompt. If the server reports `unknown`,
discard the old card. Each new prompt needs a fresh decision from the person.

**Ungated, and low-yield.** These name a session but return only skill state, not its contents:
`GET /skills/catalog`, `POST /skills/refresh`. They are listed as a measurement, not as a ruling:
nothing in the source records a decision to exempt them, so read this row as "not gated" rather
than "deliberately not gated". `POST /agent/read_resource` was on this list until 2026-09-09 and is
now gated, as the row above explains. `GET /agent/tools` and `GET /agent/callable_tool_count` were on
it until 2026-09-10. QA then measured the first handing a private chat's private-connector tool names
to a caller holding only the secret (M2), and both are now gated. `GET /agent/computer_use/setup` names no session at
all: it reports whether this host can run Biorouter Copilot, and is ungated.

**Ungated, and a known residual.** These reach or describe a private session without the gate. None
returns a transcript, so none is the boundary this feature defends. None is closed either, and a
reader should not infer from this page that the surface is complete:

| Route | What an ungated caller gets |
|---|---|
| `GET /sessions/insights`, `GET /sessions/activity` | Machine-wide counts and per-day usage. Aggregates that name no chat. |
| `schedule.json`, the file | Not a route, and listed because it bypasses every schedule route above. The daemon follows this file and picks up an added, changed or removed row within seconds. Biorouter does not yet stop a chat's shell from writing ordinary files. So a caller that can write the file can add, re-time or remove a schedule, name any creating chat, and mark a schedule as set going by a caller that could reach private work, without an HTTP request. The schedule routes' gate makes the HTTP surface follow the reach rule. It does not make the file a boundary. |

The daemon has no principal, so none of this is a *tier* bypass in the strict sense — a caller
holding the secret is already inside. It is the same open problem as
[#47](https://github.com/BaranziniLab/biorouter/issues/47), and the list above is a snapshot of an
enumeration rather than a proof of completeness.

## Troubleshooting

**`403` with a long refusal that points here.** You sent no `X-Caller-Provider`, or a value that did
not resolve private. Check the spelling against `GET /config/providers`. The refusal names this page
and deliberately does not name the header: its reader is far more often a model than a person, and a
refused caller handed a header to add would read that as permission to retry, which is exactly what
the refusal exists to foreclose. The mechanism lives here, where the reader is you. The refusal is
also identical for "this chat is private" and "there is no such chat", deliberately — so a `403` is
not evidence the session exists.

**`403` saying the daemon was started without a user-action key.** A different state: this daemon
holds no key with which to verify a human, which is normal for `just run-server`, a hand-run
`biorouterd agent`, and `biorouter serve`. The capability header is unaffected and still admits a
private chat on that daemon — a capable caller never reaches the reach gate's version of this
message, because capability is checked before proof. If you are seeing it, your caller is public,
or the session is a delegated subagent's: changing, stopping or steering a subagent from its tab
needs proof that a person acted, whatever the capability, and that refusal says so in its own
words.

**The header worked yesterday and now does not.** The tier came from the daemon's own registry, so a
provider removed from `config.yaml`, or renamed, now resolves public.

**`200` but a null conversation.** Reach is not the problem — `GET /sessions/{id}` carries the full
message list once there is one, and reports `null` for a session that has not yet stored a message.
A session created by `POST /agent/start` is empty until its first turn runs, and it is also still
*public* until then: the classification ratchets when a turn binds a private model, not when the
provider is set. So a brand-new session on a private provider is reachable without the header, and
becomes unreachable after its first turn. That is the ratchet working, not a flapping gate.

## Related documentation

- [Reaching Biorouter from a browser](browser-access.md) — `biorouter serve`, the access token, and why a browser session cannot change its model.
- [Privacy tiers](../security/privacy-tiers.md) — the classification system this header states a capability against; read its "What shipped, and what did not" section first.
- [Headless Linux deployment](headless-linux.md) — running the daemon as a long-lived service, which is where most automation points.
- [How browser-served Biorouter is built](serve-architecture.md) — how the daemon authenticates a request, and what `X-Secret-Key` does and does not prove.
- [biorouter CLI command reference](../cli/command-reference.md) — `session watch`, `send` and `attach`, which send this header for you.
