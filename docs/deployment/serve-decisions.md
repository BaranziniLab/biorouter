# Decisions behind `biorouter serve`

> **What this is.** The decision records governing browser-served Biorouter — why the daemon
> serves the interface itself, why a browser session started out unable to change its model and
> how the person in the served page now sets up providers (SD-18), why every chat starts on the
> model the host chose, why the standalone `biorouter-headless` binary was
> retired, how long the launch token stays good for, which chats the deprecated
> `biorouter web` may still open, when a decision model may make a chat public there, what app
> pages on the served origin may do with a microphone grant, how the person on the page
> updates it, who in the page reads the dictation history, who may act on skill updates (SD-21),
> who may check the host's models (SD-22), who may report a window's settings (SD-23), when an
> artifact preview may ask for an automatic repair (SD-24), and who picks the look of a figure
> (SD-25). Each record states the ruling, the alternatives it displaced, and the consequence a
> future change would have to accept.
> **Status:** Current.
> **Audience:** developers working on the daemon, the CLI, or release packaging; agents making
> changes anywhere near the serving path.

Biorouter can be reached from an ordinary web browser: `biorouter serve` starts the daemon,
hands it the built interface, and prints a URL. Before this existed, the same job was done by a
separate `biorouter-headless` binary that spawned the daemon and reverse-proxied it — shipped
only as a Linux tarball, and only to a provisioned server.

This page records the decisions that replaced that arrangement. They were taken together, and
several of them only make sense as a set: the reason a browser session cannot switch models
(SD-1) is also the reason it needs no proof-of-user mechanism, which is the reason the daemon
can be spawned with a closed stdin (SD-7) — and the reason every control that needs that proof
must say so before the user reaches for it (SD-8), the reason the controls that stop and settle
a turn answer to the reach gate there instead (SD-11), and the reason the one model the
operator chose must not need that proof at all (SD-12). Read [the architecture](serve-architecture.md)
for how the result is built, and [browser access](browser-access.md) for how to use it.

Records are identified `SD-n` — *serve decision*. The numbering is stable; a superseded record
keeps its number and says what replaced it.
SD-1 to SD-14 keep their original heading punctuation (an em dash) so existing anchors such as
`#sd-12--…` stay stable; SD-15 onward use a colon.

---

## SD-1 — A browser session cannot change its model or provider, and that is the point

> **Superseded in part by [SD-18](#sd-18-the-person-in-the-served-page-sets-up-providers-and-an-agent-still-cannot)
> (owner ruling, 2026-11-14).** The person in the page `serve` printed now chooses the host's
> providers and default model there. A caller holding only the daemon secret is still refused
> as below, and an open chat still keeps the model it started on.

**Ruling.** `POST /config/set_provider` (`set_config_provider` in
`crates/biorouter-server/src/routes/config_management.rs`) continues to refuse a request that
carries no proof a human made it. Browser-served Biorouter installs no such proof. A browser
session therefore runs whatever provider and model the machine was already configured with, and
the model picker is inert.

> **Note.** Until 2026-09 this record named the route `POST /config/provider`. No such route
> exists, so an audit of SD-1 that followed the old text measured a 404 and could read it as
> "no gate". The gate is on `/config/set_provider`, which answers a browser session with 409.

**Why.** This looks like a missing feature and is actually the privacy boundary holding. The
privacy tier system (issue #56) classifies a conversation by the sensitivity of what it has
touched, and a session that has reached a private model may never later reach a public one. The
guarantee rests on knowing which model a conversation ran against. If a browser tab could
rebind the provider mid-session, that knowledge would depend on a control living in page
JavaScript — reachable by anything running in the page, which is precisely what the desktop
app's proof-of-user mechanism (DR-16) exists to prevent.

Fixing the refusal would have meant minting a user-action key somewhere a browser could reach
it. Leaving it in place means the operator chooses the provider once, at the terminal, before
anyone opens a tab — and the tier that choice implies holds for every session in that daemon.
A run started against an institutional Bedrock model is private for its whole life; one started
against a commercial model is public for its whole life. Neither can drift.

> ⚠ **The first half of that sentence was unreachable until SD-12.** A `serve` daemon holds no
> user-action key, and the new-chat bind asked for that key's proof before binding a private
> model — so with an institutional model configured, no chat could be started at all, and the
> interface showed nothing (the 2026-09-10 QA run, finding F1). See
> [SD-12](#sd-12--a-new-chat-starts-on-the-operators-model-without-a-proof-and-nothing-else-does).

**Displaced alternatives.**

- *Mint a digest scoped to a loopback bind.* Rejected: it makes the guarantee depend on the
  bind address, so the same code path is safe or unsafe according to a flag, and the failure is
  silent.
- *A per-tab key.* Rejected: it puts the key in the page, which is the thing being avoided.
- *Pre-seed providers out of band and accept the refusal.* Adopted — this is the ruling.

**Consequence to accept.** The interface must explain the refusal rather than appear broken. A
disabled picker with a reason is the requirement; a 409 toast is not.

> **Added 2026-09-28: a provider's destination is the host's too.** A browser served by
> `biorouter serve` cannot change a setting that decides where a provider sends its requests and
> credentials: a host, endpoint, base path, region, CA or client certificate path, or a coding
> agent's command. Whoever changes the host decides who receives the saved key, so
> `/config/upsert` and `/config/remove` refuse such a change without the proof, and so does a
> custom provider's URL change that keeps its saved key or headers. Saving the value already
> there is fine, and a custom provider may move to a new URL when the key is typed again. The
> provider form shows these fields read only, with a note saying they are changed on the host
> with `biorouter configure`. The desktop app's keyless fault state behaves the same way. The
> list is `DESTINATION_CONFIG_KEYS` in `crates/biorouter/src/providers/destination_keys.rs`.
> Ollama and llama.cpp hosts are not in it: they send no credential, and stay privacy capability
> keys, governed by the master switch.

> **Why this closes an open question.** `docs/security/privacy-tiers-execution-plan.md` Open
> Question 23 left the headless case explicitly unruled, noting that such a deployment "has no
> GUI, so there is no process that can mint a key on the user's behalf." SD-1 answers it: none
> is minted, and the capability is withdrawn rather than approximated.

---

## SD-2 — Loopback by default; reaching it from another machine is an explicit act

**Ruling.** `biorouter serve` binds `127.0.0.1` unless told otherwise. A non-loopback bind must
be requested explicitly, and when it is, a browser token is mandatory rather than optional — the
command refuses to start without one.

**Why.** The default is the case that needs no threat model: a browser and a daemon on one
machine, reachable by nobody else. The remote case is real and supported, but it is a different
posture — the port is exposed to whatever network the interface is on — and the person taking it
should have said so.

Making the token mandatory on that path rather than merely available is the load-bearing half.
An optional credential on an exposed port is not a credential; it is a setting nobody changed.

**An empty token is not a token.** Until 2026-11-16 `--token ''` and `--token '   '` were accepted,
so `serve --host 0.0.0.0 --token "$UNSET"` satisfied this rule with a gate anyone opened with
`?t=`: the banner printed that address and it set a session cookie. `serve` now trims the flag,
exactly as it trims `BIOROUTER_BROWSER_TOKEN`, and refuses a blank one before anything starts, the
way `biorouter web` refuses an empty `--auth-token` (SD-13). A blank variable still reads as unset,
so a token is minted, because an environment file is where a stray blank line is a typo rather
than a choice. A token holding a `;` or a control character is refused from either place: the
browser keeps the token in a cookie, which cannot carry those, so the printed address would never
work.

**Consequence to accept.** There is no configuration that exposes the port without a token. An
operator who wants an unauthenticated LAN service has to put something else in front of it, and
that is the correct amount of friction.

---

## SD-3 — The daemon serves the interface; the reverse proxy is deleted

**Ruling.** `biorouterd` gains the ability to serve the built interface directly. The
reverse-proxying front door is removed, not fixed.

**Why.** Same-origin is not a tidiness argument, it is what makes three separate problems stop
existing:

- **WebSockets work.** `/ui/workspace` and `/apps/{id}/agent` are daemon routes. Reached
  same-origin they need no proxy support at all. Through the old proxy they could not work —
  the `Connection` header was stripped by the request allowlist, `upgrade()` was never called,
  and the inbound upgrade was never extracted. Any one of those was fatal, and the client
  retried forever rather than reporting it.
- **The credential stops being handled twice.** The proxy injected the daemon secret on behalf
  of whoever connected. With one process there is one secret and one place that checks it.
- **The interface's own endpoints land behind authentication.** They were previously served by
  a router with no auth layer at all.

The change removes more code than it adds: the proxy, the child-process supervisor, the
readiness poll and both header allowlists all go.

**Displaced alternatives.**

- *Keep the proxy, split the crate into a library and a thin binary.* Rejected: it preserves
  every problem above and adds a WebSocket-proxy rewrite plus a deliberate origin relaxation.
  Its one advantage — surviving an unreachable daemon — is worth nothing when the daemon is the
  product.
- *Ship the standalone binary on every platform.* Rejected; see SD-6.

---

## SD-4 — One serving shape: the interface is served at the root

> **Superseded by [SD-15](#sd-15-behind-a-reverse-proxy-at-the-root-or-under-a-path) (2026-10-16).**
> The interface works under a path prefix again, without the rewriting described below: the
> bundle is relative and the daemon names its mount in a `<base href>`.

**Ruling.** The interface is served at `/`. Serving it under a path prefix is not supported.

**Why.** The prefix mode existed to sit behind a reverse proxy at a subpath, and it cost a
disproportionate amount: the built bundle bakes root-absolute asset URLs into its JavaScript and
its stylesheets as well as its HTML, so supporting a prefix meant rewriting each of those and
registering per-asset routes for the rewritten copies. That machinery, and the bulk of the tests
around it, exists only to serve the prefix case.

Serving at the root makes the bundle's own URLs correct as built. An operator who needs Biorouter
at a subpath can give it a hostname instead — which is what a browser application with absolute
asset URLs wants anyway.

**Consequence to accept.** This removes a capability. It was reachable only by passing an
explicit flag, and the deployment it was built for disabled the proxy that would have used it.

---

## SD-5 — The verb is `serve`; `headless` remains as an alias

**Ruling.** `biorouter serve` is the command. `biorouter headless` is kept as an alias and
continues to work. Documentation leads with `serve` and mentions the alias once.

**Why.** `serve` says what the command does to someone who has never read this page. `headless`
describes the deployment it came from, and the word already means non-interactive prompt mode
elsewhere in the interface — a second meaning on the same word in the same command surface is a
cost paid by every reader.

Keeping the alias costs one line and protects anyone following existing instructions.

---

## SD-6 — The standalone binary and its Linux tarball are retired

**Ruling.** The `biorouter-headless` crate is removed. The
`biorouter-headless-linux-x64.tar.gz` release asset is removed with it. The release ships ten
assets rather than eleven.

**Why.** Once the daemon serves the interface (SD-3), the standalone binary has no remaining
job: it existed to spawn and proxy a daemon that now needs neither. Keeping it would mean
shipping a third executable in every artifact to duplicate a capability the daemon already has.

The distribution story is simpler as a result, and matches how the product is actually
installed: the desktop application for people who want a desktop application, and the
command-line packages for people who want a server — including the Linux command-line-only
packages, which carry no interface bundle overhead they cannot use.

**Consequence to accept.** The asset count assertion in the release script, the verification
phase, and the download page's filename list all move together. A drop from eleven to ten must
be deliberate in each place, because each is a tripwire designed to catch exactly this.

> **Note.** "Headless" is overloaded in the release scripts and means two unrelated things. The
> `cli-linux` packages are described as headless because they carry no graphical application;
> they are unaffected by this decision and continue to ship. What is retired is the separate
> browser-serving binary.

---

## SD-7 — `serve` spawns the daemon; the command-line interface does not link the server

**Ruling.** `biorouter serve` starts `biorouterd` as a child process. It does not run the
server in-process.

**Why.** `biorouter-cli` deliberately carries no dependency on `biorouter-server`, and the
boundary is documented at the one place that came closest to crossing it
(`crates/biorouter-cli/src/commands/session_watch.rs`, which duplicates a header constant rather
than import it). Running the server in-process would erase that boundary and merge two large
binaries into one.

Spawning also matches what the desktop application already does, so there is one supervision
model rather than two.

**Consequence to accept.** The child's standard input is closed rather than carrying a
proof-of-user digest. Under SD-1 that is the intended configuration, not a limitation — but it
means the daemon a `serve` session talks to is deliberately less capable than the one the
desktop application starts, and anything that assumes otherwise is wrong.

**And the child must never outlive the parent.** The daemon, not `serve`, holds the port,
answers the browser token and serves the shell carrying its secret, so a `serve` that exits
without stopping it has revoked nothing. `serve` therefore stops the daemon on every path it can
run code on, and on Unix starts it with `--exit-with-parent` so that it stops itself on the paths
`serve` cannot — see [how `serve` starts and stops the daemon](serve-architecture.md#how-serve-starts-and-stops-the-daemon).
A comment in `serve` claimed the first half from the start; until 2026-09 neither half was true,
and only a terminal's `Ctrl-C`, which signals the whole process group, ever reached the daemon.

---

## SD-8 — A control that can never work here says so, rather than failing on click

**Ruling.** Everything that depends on the proof-of-user digest SD-7 declines to install must
declare itself unavailable **before** the user acts on it, and the daemon's refusal must be
distinguishable from an ordinary "you did not prove this" refusal.

Concretely: `POST /action-required/tool-confirmation` answers a refused approval with a body
carrying `reason: "unproven"` or `reason: "noKeyInstalled"` and a sentence addressed to a person;
the approval card reads `isBrowserSurface()` up front and renders that sentence in place of its
Allow/Deny buttons; and the agent is not offered tools whose only path runs through such an
approval — the three skill mutations and the extension manager's install and delete are withheld
from the advertised roster when no person is reachable.

**Biorouter Copilot is the same case unless the operator set an approval key** (2026-12-08,
preview 2's SV-2). Its card is answered with the person's own key on the desktop, or in a browser
with the passphrase `serve --computer-use-approval` set at the terminal. A `serve` started without
that flag holds neither, so every Allow answered `NoKeyInstalled`, yet the model was still offered
Copilot and a served chat that asked for a setting raised a card whose Allow could never work. The
daemon now publishes, once at start, whether an answer can land
(`auth::computer_use_approval_possible`, the two answers `computer_use_action_proof` admits). Where
none can, Copilot's tools are withheld from the model's roster
(`computer_use::withhold_where_nobody_can_approve`) and a direct call is refused before a card is
raised, with a sentence that names the flag (`computer_use::NO_APPROVER`). With the flag, the card
keeps its key field: the operator chose the passphrase at the terminal and hands it only to the
person allowed to approve, which is why a browser may answer there.

**A delegated subagent's tab is the same case** (2026-09-11; SD-11 recorded it as open). A
subagent's chat is where the proof decides everything — a message there is recorded as a person
intervening, and the parent is told so — and the daemon refuses these writes to it from a caller
that cannot prove a person acted: `POST /reply`, `POST /agent/cancel` and the two continuation
routes SD-11 admits elsewhere, `POST /interrupt` (which asks for the proof on every daemon, so it
refuses here for its own reason rather than SD-11's), `POST /agent/stop`, the extension routes,
`POST /agent/update_working_dir`, and `POST /agent/resume` itself. On a `serve` daemon that is every caller, so from the tab's own controls
there is nothing to do but read.

⚠ **That is an enumeration, and it must not be read as "every write".** It said "every write" for
one day and was wrong on its own terms: `POST /agent/update_working_dir` — which repoints a chat at
a directory of the caller's choosing and restarts its agent there — consulted only
[`session_reach`](../security/privacy-tiers.md), the privacy gate, which is *deliberately inert for
a public session*, and a delegated child's chat is normally public. It is on the list above because
it was gated (2026-09-12); the claim is stated as a list because the sweep that found it found
eight more session-addressing writes that reach a child's row and ask nothing about it — `DELETE
/sessions/{id}` (which cancels the child's in-flight turn before deleting, so it is a Stop by
another name), `PUT /sessions/{id}/name`, `PUT /sessions/{id}/user_workflow_values`, `POST
/sessions/{id}/edit_message`, `POST /sessions/{id}/diverge`, `POST /agent/call_tool` and `POST
/agent/read_resource`. All predate this record. What SD-8 is about is the tab's own controls; a
sentence claiming the API surface as a whole is closed would be [#47](https://github.com/BaranziniLab/biorouter/issues/47)'s
claim to make, and #47 is open.

**`GET /agent/callable_tool_count` was gated in the same pass**, and for a reason worth separating
from the tab: the renderer stopped *calling* it for a subagent's chat (below), and a client that
avoids an ungated route leaves it ungated. It answers through `get_or_create_agent`, so an unproven
caller naming any chat could mint an agent for it, and the route's own 424 would then report what
it had found. It now consults `session_reach` before the agent is fetched, like `GET
/sessions/{id}` and `POST /agent/resume`.

⚠ **The two 403 bodies differ, and that is recorded rather than smoothed over.** A public
subagent's chat is told it is a subagent; an id that does not exist is told only that it is out of
reach. In isolation the pair is an existence oracle for subagent ids. It is dominated, and the
measurement is in
`routes::agent::resume_update_security_tests::a_private_subagent_and_an_unknown_id_are_refused_in_the_same_words`:
for a **private** subagent the two refusals are byte-identical, because `session_reach` fires first
and its one sentence answers "private" and "no such chat" alike; and for a **public** one the same
unproven caller is answered **200** by `/agent/resume` on an ordinary public chat and **200** by
`GET /sessions/{id}` on the subagent's, `session_type` included — so the body discloses nothing the
route next door does not hand over outright. ⚠ With the privacy master switch **OFF**
`session_reach` returns `Ok` before its store read, so the private row joins the public one and the
pair separates for every chat on the machine. That is the switch's pre-existing blast radius
(DR-17), not this route's, and it is not closed here.

It could not even be read. The renderer loaded every chat through `/agent/resume`, so a subagent's
tab rendered *"Could not load this chat"* over the daemon's refusal — including the tab the daemon
itself opens to show a subagent it has just spawned. Measured against a real `biorouter serve`:
`POST /agent/resume` answered 403 for the child while `GET /sessions/{id}` and
`GET /sessions/{id}/events` answered 200 for the same chat. In a browser the tab now loads through
those two reads, and never asks for the agent — not `/agent/resume` again, not the rejoin (which
re-POSTs `/reply`), and nothing that reads AGENT state, because `/agent/callable_tool_count`
answers through `get_or_create_agent` and would mint a bare placeholder agent under the child's
session id. A note takes the composer's place, one line takes the header Stop's, and the
transcript's "still working" nudge stops pointing at a composer that is not there
(`ui/desktop/src/components/subagent/subagentReadOnly.ts`).

⚠ **The tab decides this at mount, and the badge the daemon's own workspace frame put on it is
not enough on its own.** In a browser the two reads queue behind the page's open event streams —
six connections per origin, one stream per observed tab — and with a subagent running the refused
resume alone took 4.8 s, with the session read still pending five seconds later. All of that is
the running window, which is exactly when the ordinary composer was offering a Stop that could
only be refused. The badge is the one source known at mount, so it was added first; but
`tabAnnotations` is ordinary renderer state written only from live daemon frames, while the tab
LAYOUT is persisted per window — so a page **reload** restores a subagent's tab with no badge, and
a tab reached from History never had one. Every source then read "no", and "no" mounted the
composer: the decision **failed open on reload**, which is the opposite of SD-8's promise.

So the decision has **three** states, not two (`subagentComposerKind`): a subagent's chat, a chat
that is definitely not one, and *not yet known*. A boolean reported the third as the second. In a
browser the third **withholds** the composer rather than mounting one that may have to be taken
back; on the desktop, which holds the key, it changes nothing. The cost is close to invisible,
because the transcript of a browser chat does not paint until that same read lands either — and
the two states that could turn withholding into a lockout are resolved deliberately: a tab with no
session id yet (the empty tab before a first message) and a chat the store could not load at all
both count as "not a subagent".

**Two writes the missing composer never reached**, both inside the transcript rather than under it,
and so both still live on a read-only tab until they were withheld by the same flag: an
**elicitation card**, which posts its answer through `/reply` exactly as the composer does, and
**artifact auto-repair**, which needs no click at all — a figure that fails to render is the
trigger, and `shouldAutoRepairArtifact` is satisfied by a subagent's chat because that chat really
is live. Both are withheld by passing no callback, which is how the read-only transcript surfaces
already withhold them: `BioRouterMessage` renders the elicitation form only when handed a submit
callback, and `ArtifactViewer` installs its `postMessage` listener only when handed `onRenderError`.

**Marking a chat public is the third case, and the worst of them** (2026-09-12). Measured on a
real `biorouter serve`: History's row menu offered **"Make this chat public"** on a private row
with `aria-disabled` absent, `title` absent and no note; the destructive-confirm dialog then asked
the user to type the last six characters of the chat id; and `POST /sessions/{id}/declassify`
answered **403** carrying `DECLASSIFY_NEEDS_USER`, which the renderer showed verbatim in a toast:

> …this request carried no proof it came from them. Nothing was changed. Do not retry… If this chat
> no longer holds anything private, stop and ask the user to mark it public from the chat history.

That sentence is addressed to an AI agent that tried to declassify on a user's behalf, and its
advice is *hand this to the person, in the chat history*. The reader was the person, in the chat
history. An inescapable loop, shown to a human — the exact failure SD-8 exists to forbid, on the
one control in the product that **lowers** a chat's privacy.

⚠ **It cannot be made to work here, and that is the ruling rather than a limitation awaiting a
fix.** Three separate reasons, and any one of them is sufficient:

1. The `X-User-Action` digest is the *only* thing that distinguishes a person from a model to this
   daemon, and a `serve` daemon is started with stdin closed, so it holds none (SD-7). The browser
   page and a model-driven caller present byte-identical credentials.
2. Admitting `X-Secret-Key` in its place would admit every caller that can read that secret, which
   issue #56 §9.3 A1 measured to be any developer-enabled agent shell — to the single operation
   that reverses the ratchet, and the one whose damage cannot be undone (a re-raise writes a second
   ledger row under a different provenance, so the audit trail then says something happened that
   the user believes did not).
3. The second gate cannot cross the gap even in principle. A chat graded onto the typed control
   also needs the operating system to confirm the user (DR-20), and that prompt is raised on the
   machine running the daemon, which is not where the browser is.

So the control declares itself unavailable **before** the click, in the browser only, and the
desktop path — including §12.4's typed-confirmation dialog, which is deliberate friction on an
irreversible privacy change — is untouched. Both of §12.1's entry points are covered: History's row
menu renders the reason as an inset note and disables the item, and the saved-chat page's action bar
replaces its "Make public" button with a line carrying the short reason (a tooltip would be
unreachable there — `buttonVariants` sets `disabled:pointer-events-none`, which is why the Share
button beside it has had a tooltip nobody can trigger). `ui/desktop/src/components/sessions/declassifyOnBrowser.ts`
holds the words.

**And the daemon now has a sentence for a keyless caller.** `declassify_session` asked
`is_user_action`, whose boolean collapses `Unproven` and `NoKeyInstalled` into one answer; it now
reads `user_action_proof` and answers `NoKeyInstalled` with `DECLASSIFY_NO_USER_KEY`, in the register
`SESSION_REACH_NO_KEY` and `SUBAGENT_CONTROL_NO_KEY` already use. That half matters independently of
the renderer, because `biorouter session declassify` pointed at a keyless daemon, a script, or a
model in a hand-run `biorouterd agent` all read the same body and would all have been sent round the
same loop. ⚠ **Nothing that was refused becomes permitted**: both verdicts still 403 and still write
nothing, and the refusal is still chosen before the row is read, so it remains the same bytes for a
private chat, a public one and an id that never existed
(`tests/declassify_no_user_key.rs::the_keyless_refusal_is_the_same_bytes_for_every_target`).

**Resetting app data is the fourth case, and unlike the other three it used to work here**
(2026-09-14). `POST /reset` and `GET /reset/preview` took no headers at all, so a `serve`
browser could reset — and so could anything else holding the daemon secret. Measured on a
sandboxed daemon: holding only `X-Secret-Key`, `POST /reset {"categories":["history"]}` answered
200 and emptied the session store, a private chat included, while `GET /sessions/{id}` for that
chat answered 403. Both routes now answer only `X-User-Action`, which this daemon cannot check,
so the browser loses the reset. That is the cost, and it is the same trade as reason 2 above: the
browser's credentials and a model's are byte-identical here, and the operation destroys data that
cannot be recovered. ⚠ **A stated private provider does not admit it either**, although it admits
reading a private chat: reaching a chat is a question about what a model may see, and a reset is a
decision. The Reset panel shows a note in place of its buttons and never asks for the preview
(`ui/desktop/src/components/settings/app/resetOnBrowser.ts`), and the daemon's keyless refusal,
`RESET_NO_USER_KEY` in `routes/reset.rs`, names the machine running the daemon as where the control
works (`tests/reset_no_user_key.rs`).

**Capturing the preview panel is the fifth case, and the only one that has nothing to do with the
proof** (2026-09-14). A person's "Send a region to the chat" and the agent's
`workspace_read_panel { capture: true }` both end in `captureRegion`, a compositor grab by the
Electron window — the only thing that sees into the sandboxed frames most previews draw in — and
the bridge `renderer.tsx` installs for a browser has no window and no such method. Both call sites
guarded the bridge and not the method, so in a browser the drag threw, the selection overlay stayed
up until Escape, and the agent was handed `renderer error: TypeError: window.electron?.captureRegion
is not a function` as the tool's result (measured on `serve`). The calls now treat a missing method
as a capture that did not happen; the camera button is disabled with its reason as the tooltip; and
the agent is told a capture can never succeed on this surface and to read the panel's text instead,
which does work, rather than that it failed "right now". A DOM-walking screenshot library is not a
fallback: it returns an empty box for a sandboxed frame, a blank picture captioned as the user's
selection. `ui/desktop/src/components/artifacts/captureOnBrowser.ts` holds the words.

> **Note.** Since renamed. On 2026-12-15 the side panel was rebuilt with one bar, and the person's
> control is now **Select an area** (`selectArea` in `ui/desktop/src/components/artifacts/copy.ts`).
> It no longer sends a region: its **Ask about it** attaches a picture of the area to the message
> box. In a served page there is no camera button: Select an area sits in the bar's `⋯` menu,
> disabled, with the reason written under it (`annotateBrowserReason`, read by
> `panel/useAreaSelection.tsx` and drawn by `panel/PanelBar.tsx`). The agent's capture refusal is
> unchanged. See [The side panel's bar](../desktop-ui/preview-panel/panel-bar.md#select-an-area).

**Why.** SD-1 already required that *"the interface must explain the refusal rather than appear
broken"*, and stated it about the model picker. The same argument covers every proof-backed
control, and an approval card is the worst case: three buttons that look live, a bare 403 on
click, and a refusal written for an AI agent. Withholding the tools is the other half — a model
that proposes an install it can never finish has wasted a turn and taught the user that the
feature is broken rather than absent.

**What this is NOT.** It is not a security change. Nothing that was refused becomes permitted;
the gate in `confirm_tool_action` is unchanged in what it allows. This record is about a surface
telling the truth in advance, which is exactly the asymmetry the privacy work rests on: a user
who insists may proceed past a warning, but nothing proceeds automatically.

**Consequence to accept.** The advertised tool roster is now a function of how the daemon was
started, so two daemons on the same machine can offer different tools. The availability flag is
sampled once per roster and threaded, rather than re-read inside each declaration, so a roster
can never half-believe a person is reachable.

---

## SD-9 — The launch token works until the daemon stops; it is not single-use

**Ruling.** `GET /?t=<token>` exchanges the token for the session cookie every time it is
presented, not only the first time. The exchange takes the token out of the address bar; it does
not consume it. The token stops working when the daemon stops — which SD-7 ties to `serve`
stopping — or, for a token the operator chose (`--token`, or `BIOROUTER_BROWSER_TOKEN` in the
environment `serve` runs in), when a different one is chosen.

**Why.** The token was first described as "spent on the first request", and that was never true:
the 2026-09-10 QA run redeemed one token four more times after the first and got a 303 each time.
The choice was then whether to make the description true or correct it, and single use cannot be
had without breaking what the product promises:

- **It would be a different mechanism, not an added check.** The session cookie's value *is* the
  token — the daemon compares both against one string — so a "spent" token would still open the
  shell for anyone who set the cookie by hand. Real single use needs a cookie the daemon mints
  and remembers: a session table, emptied by every restart.
- **The supported uses need a second redemption.** A second browser, or a colleague on a shared
  host, where everyone who opens the address is the same user; the same browser after it has
  dropped its session cookie, which carries no expiry and may be discarded when the browser
  closes; and a bookmark of an address fixed with `--token` or `BIOROUTER_BROWSER_TOKEN`, which
  [browser access](browser-access.md) offers precisely so that the address survives restarts.
  A service unit is the case that needs the variable rather than the flag: nobody is watching its
  terminal for a new token, and a flag on `ExecStart` is visible in `ps` to every user on the
  host. ⚠ `serve` ignored that variable and minted a token over it until 2026-09-12, which made
  the systemd recipe in [headless Linux](headless-linux.md) unusable as written; honouring it
  needed no new ruling, because a fixed operator-chosen token is the shape this record already
  provides for.
- **Things other than people fetch links.** A browser prefetching a pasted address, or a chat
  client unfurling it, would spend a single-use link before anyone clicked it.

What the exchange is for is keeping the token out of browser history and out of the `Referer` of
everything the page loads afterwards, and the exchange does that whether or not the token is
consumed. (It answered with a redirect until 2026-09-28 and now answers a page that moves on to
`/`, so that its `SameSite=Strict` cookie survives a navigation `serve --open` starts from a file;
this record is unchanged by that.)

**Displaced alternatives.**

- *Single use, with a session cookie minted by the daemon.* Rejected for the reasons above.
- *Keep the word "spent".* Rejected. In a section about security it reads as single use, and an
  operator who believes a leaked address stopped working after its first use has the wrong
  picture of their exposure.

**The cookie is named for the daemon's port.** The session cookie's value is the token, and since
2026-11-16 its name is `biorouter_session_<port>`. A browser keeps cookies by host, not by port, so
with the one fixed name `biorouter_session` a second `serve` on the same host replaced the first
one's cookie and the first page asked for its token again. The daemon accepts its token under the
plain name earlier versions set and under any port's name, because the value is what is compared:
reading another port's cookie admits nothing the token does not, and a browser keeps its session
across an upgrade when the token stays the same. The page a browser without the cookie gets says
the address works until `serve` stops; it said the address "is shown once per launch" until the
same date, which read as single use.

**The banner prints the token only where nobody else reads it (issue #524, 2026-11).** Because
the token is good until the daemon stops, an address printed into a log is a credential handed to
every reader of that log. Under systemd, `serve`'s output is the journal, which other accounts can
read (the `adm` group on Ubuntu), and it printed the whole address there on every start. The banner
now prints the token only for a token minted for this launch when stdout is a terminal, or when the
operator passes `--print-url` (which, aimed at anything but a terminal, prints a note first). A
token the operator supplied, through `--token` or `BIOROUTER_BROWSER_TOKEN`, is never printed
without `--print-url`: the operator has it. Everywhere else the banner prints the address without
its query and names `biorouter serve url`, which prints the whole address from a file only the
account running `serve` can read (mode `0600` in a `0700` folder, removed when `serve` stops). The
file is no wider than the token already is: the daemon's environment, which the same account can
read, holds it too. Nothing about the token's lifetime changes. Pinned by the `issue_524_` tests in
`commands::serve` and `cli`.

**Consequence to accept.** The address `serve` prints is a bearer credential for as long as the
daemon runs. Revoking it means stopping `serve` — which is why SD-7 requires that the daemon never
outlive it — and, for an address fixed by the operator, choosing a new token and restarting. Treat it like the
password it is. `the_token_is_not_consumed_by_the_exchange` in `routes::web_ui` pins the
behaviour, so changing it means revisiting this record, not making a quiet fix.

---

## SD-10 — The served interface keeps its operator's reach on listings and knowledge bases, and gains nothing else

**Ruling (2026-09-11).** Since the privacy fix for QA findings H2 and M1 (2026-09-10), every
daemon route that lists chats, or names, lists or reads a knowledge base, answers a caller that
holds only the daemon secret as a **public model**: private chats are left out of lists, and a
private knowledge base is refused. The desktop application is told apart by the proof-of-user
header it sends. A `serve` daemon holds no such proof (SD-7), so it recognises its **own
interface** another way. A request that carries the served document's session cookie, on a daemon
started with a browser token, is given the tier implied by the provider the operator configured
(SD-1). That tier is read once at launch: the declared tier of the configured provider. (It was
reduced with `least` over a configured lead provider until lead/worker mode was retired on
2026-11-11; the daemon now carries a lead/worker setup onto `BIOROUTER_PROVIDER` before it reads
this, and a subagent's default worker model never changes a chat's tier.)

- On a **private** provider (institution-hosted, or local), the History list and the Knowledge
  view show private chats and knowledge bases, as they did before the fix.
- On a **public** provider they show public ones only. That is also what any caller holding just
  the secret sees.

**Why.** SD-1 already makes every session in a `serve` daemon run on the operator's provider, so
that provider's tier is the only capability the interface can be said to have. The cookie is what
separates the interface from anything else holding the secret. Without it the fix would have had
to go one of two ways, and both are wrong. One strips an operator on a private provider of their
own history and knowledge, which is a hard regression. The other hands every holder of the secret
the operator's reach, which reopens H2 on every `serve` daemon.

**What it does not do.**

- **It reaches no private transcript.** The transcript gate, and every route that names one chat
  (open, export, the live event stream, delete, rename, and the rest), never read this standing.
  They judge a `serve` browser exactly as they judged it before this ruling: on the proof it
  carries, which is none (SD-7), and on the capability it states with `X-Caller-Provider`, which
  they judge as they judge any caller's. An interface that states no capability — the case this
  ruling was written against — sees private chats in its History list that it cannot open, delete
  or rename. That is SD-7's limitation, left where this ruling found it, and it keeps deleting a
  chat from ever being easier than reading it. Letting the transcript gate honour the cookie
  itself would be the first time a gate widened. It is an **open decision**, recorded here and not
  taken.
- **It is not authentication, and not a proof of a person.** `biorouter serve` passes both the
  secret and the browser token in the daemon's environment. A caller that can read one can read
  the other, which is the residual the `X-Caller-Provider` header already carries
  ([issue #47](https://github.com/BaranziniLab/biorouter/issues/47)). It never satisfies a
  proof-of-user check, so SD-1 and SD-8 stand exactly as they were.
- **It follows the address, not a person.** The token is not single-use (SD-9), so every browser
  that opens the address `serve` printed gets this standing: a second browser, a colleague on a
  shared host, a bookmark of an address fixed with `--token`. That is no more than the address
  gave before this ruling, when these listings and knowledge-base routes were open to any caller
  holding the secret the served document carries. Revoking the standing means what revoking the
  address means: stopping `serve`.
- **A `--no-token` daemon gives it to nobody.** Without a token there is no cookie, and the
  interface cannot be told apart from any other local caller. Such a daemon shows public chats and
  knowledge bases only.
- **It creates no cross-site request forgery surface.** The cookie is `SameSite=Strict`, so no
  cross-site request carries it, and every API request still needs `X-Secret-Key` to reach this
  standing at all. It can only narrow a caller that already holds the secret, never admit one that
  does not.

**Consequence to accept.** Two `serve` daemons on one machine, configured with providers of
different tiers, show different subsets of one shared history and knowledge store. That follows
from SD-1, which already made the provider a property of the daemon rather than of the tab.

Implemented in `crates/biorouter-server/src/auth.rs` (`install_served_operator`,
`served_operator_capability`) and `routes::session_reach::HttpCaller`. Pinned in two places,
each asserting both halves — the interface keeps its listing and knowledge-base reach, and the
cookie gains it no transcript: `a_served_interface_keeps_its_listing_reach_and_gains_no_transcript`
in `routes::session_reach`'s lib tests, which is the copy CI runs, and
`crates/biorouter-server/tests/serve_operator_reach.rs`, which adds the keyless arm — a daemon with
no user-action key, as `serve` really starts it.

---

## SD-11 — Stop works on a daemon with no key; steering does not, and a subagent's tab stays the person's

**Ruling.** On a daemon that holds no user-action key — the one `biorouter serve` starts (SD-7), or
a `biorouterd` started by hand — **three** of the four routes that control a running turn admit
exactly the callers `POST /agent/stop` already admits there:

| Route | What it does |
|---|---|
| `POST /agent/cancel` | Stop, and the first half of Stop-and-Send. |
| `POST /agent/continuation/abandon` | Gives up a Stop-and-Send replacement. |
| `POST /agent/continuation/recover` | Takes a Stop-and-Send replacement back after a reload, or gives it up. |

That gate is `authorize_agent_control` in `routes/agent.rs`, called by name rather than written
again: the reach rule — every public chat, and a private one only for a caller whose stated
capability covers it — and then no subagent's chat.

**`POST /interrupt` — mid-turn steering — is excluded, and refuses in words.** It asks for the
user-action proof on **both** kinds of daemon, so on a keyless one it is unavailable to everybody,
the person at the browser included. Its refusal is a `403` carrying
`reply.rs::STEER_NO_KEY`, a sentence naming this daemon as what cannot check a proof rather than
telling a person to go and prove they are one (SD-8) — and never an empty body, because an empty
turn-control `403` is how `biorouter session attach` recognises a daemon that *does* hold a key and
decides to ask the person for it. *Why* is the section below.

Two things hold beside all four:

- A daemon that holds a key — the desktop application's — is unchanged. These routes take the proof
  there and nothing else, and a steer admitted there is stamped `UserDirect`, exactly as before.
- A subagent's chat is refused on a keyless daemon, as `/reply` and `/agent/stop` already refuse it
  there, and the refusal now names the daemon, not the caller, as what cannot prove a person acted
  (SD-8).

**Why.** The four routes asked for proof of a person before anything else, and on a daemon that
holds no key that proof can only refuse everyone, the person at the browser included. Measured on
2026-09-11 against a real `biorouter serve`, from the page, with the daemon secret and the host's
provider stated: `POST /agent/cancel` and `POST /interrupt` both answered `403` with an empty body.
The Stop button could stop nothing on any `serve` host, including one configured with a public
model. `crates/biorouter-server/tests/turn_control_no_user_key.rs` reproduces it on the code this
record changed: on a keyless daemon and an ordinary public chat, `/agent/stop` answered `200` and
cancelled the turn while `/agent/cancel` answered `403`. Stop is the control that ends a runaway
turn, and a chat that cannot be stopped from the only interface it has is less safe, not more.

And the refusal protected nothing. The proof is on these routes so that a model holding the daemon
secret, which AR-11 found recoverable, cannot stop another chat's turn or put words in a person's
mouth. On a keyless daemon that caller already does each of those next door:

| What the refusal withheld | Where the same caller already does it on a keyless daemon | Guarded by |
|---|---|---|
| Cancel the running turn of a chat it can reach | `POST /agent/stop`, which trips the same turn and evicts its agent besides | `authorize_agent_control` — the gate this record adopts |
| The same, as a model holding no secret at all | `workspace_close { scope: "turn" }` | `refuse_unless_writable`: the tier, and nothing else |
| Put text in front of the chat's model as the user, **before or after a turn** | `POST /reply`, which a non-subagent chat accepts, unstamped, from any caller that reaches it | `session_reach` |
| Give up a chat's pending Stop-and-Send | `workspace_close { scope: "turn" }`, which abandons every pending continuation of the chat it names | `refuse_unless_writable` |

So admitting a caller to those three gives nothing that holds the secret a capability it lacked.
The person gains the Stop button and Stop-and-Send, which the desktop application has always had.

⚠ **The third row of that table is the whole argument for the steer, and it does not hold.**
`POST /reply` takes the BR-33 single-turn lock and answers `409 CONFLICT` whenever a *different*
turn is already running in that chat; `POST /interrupt` is meaningful only while one is, and
answers `409` when none is. The two preconditions are **disjoint**: in the exact state where a
steer lands, the route said to dominate it is refused. So admitting the steer would hand a caller
holding only the daemon secret something genuinely new — attacker-chosen text injected into a turn
already in flight, *without cancelling it*, which the person watching sees as their own turn
changing direction. The nearest thing that caller already has is cancel-then-reply, and that is
**visible**: the turn dies first. It is not a tier crossing — `session_reach` still refuses a
private chat to a public caller, and the subagent rule still refuses every child's chat — but it is
a capability asymmetry, and the dominance argument is the only thing this record had to offer for
it. Hence the exclusion. (Found in the security review of this change, before it merged;
`reply.rs::steer_refusal` carries the same reasoning at the code.)

**Why the other three routes move together.** Stop-and-Send cancels with a continuation, and the
continuation mints a lease that holds the chat for its replacement: until the lease is used or
given up, every other turn in that chat is refused. A daemon that let the cancel through and
refused the abandon or the recover would wedge the chat the first time a person removed a queued
message or reloaded the page. The test binary above measures both.

**What a browser user loses, and what happens instead.** On a keyless daemon the browser's steer
is refused, and the renderer's `steer()` already treats any refusal as "fall back to an ordinary
send" (`chatStreamStore.tsx`): the text is queued and delivered when the turn ends, rather than
injected into it or lost. That is the cost of the exclusion, and it is a delay rather than a
capability the person no longer has.

**Why not stamp the keyless steer `UserDirect` and admit it?** This was the shape the record took
before the review. `UserDirect` is a claim that a person typed the text, and the subagent machinery
acts on it, so the steer would have had to arrive unstamped — which is what `/reply` gives the same
caller's message. But the stamp was never the problem: the *injection into a running turn* is, and
an unstamped steer still redirects the model mid-flight and still appears in the transcript beside
the person's own messages.

**Why a subagent's tab is not included.** That tab is where `UserDirect` means something, and
`/reply` and `/agent/stop` already refuse an unproven caller there, on every daemon. Admitting turn
control alone would give that tab a Stop that works beside a composer that cannot send, and the
rule for the tab is a decision about the whole tab rather than one of its buttons.

**Why not on every daemon.** On a daemon that holds a key the proof costs the person nothing — the
renderer attaches it to every request — and it still refuses a caller that cannot present it.
Relaxing it there buys the person nothing, and would admit an unstamped steer where the desktop has
always stamped one.

**Who can do this, and what else reaches the same place.** The two questions every privacy control
answers in writing ([privacy tiers §3.1](../security/privacy-tiers.md#31-the-review-checklist--two-questions-every-control-answers-in-writing)):

- *Who can initiate it.* On a keyless daemon, anything holding the daemon secret: the person in the
  browser and, indistinguishably, a model running in a chat on that daemon that has recovered the
  secret. Both reach the chats the reach gate admits them to, less every subagent's. On a daemon
  that holds a key, only a request carrying the proof.
- *What else reaches the same place:*

  | Other entry point to the same capability | Reachable by | Guarded by | Where that guard is called |
  |---|---|---|---|
  | `POST /agent/stop` — cancels the running turn | user; any holder of the daemon secret | `authorize_agent_control`: reach, then the subagent rule | `routes/agent.rs::stop_agent` |
  | `workspace_close { scope: "turn" \| "agent" }` — cancels the turn, abandons its pending continuations | model | `refuse_unless_writable` (the tier) | `agents/workspace_extension.rs::handle_close` |
  | `POST /active_work/{id}/cancel` — cancels a running subagent or background job by registry id | user; any holder of the daemon secret | **nothing**: the id is not a session id, so the reach gate cannot be applied | `routes/active_work.rs::cancel_active_work`; an open residual in `session_reach.rs` |
  | `POST /reply` — puts the caller's text in front of the chat's model | user; any holder of the daemon secret | `session_reach`, then the subagent rule | `routes/reply.rs::reply` |
  | `workspace_send_prompt { mode: "steer" \| "turn" }` — the same, from another chat | model | `refuse_unless_writable`; the text arrives framed as `AgentInjection`, and a private-to-public write raises a first-crossing approval | `agents/workspace_extension.rs::handle_send_prompt` |
  | `biorouter session cancel`, `attach` and `send` → these routes, and `/reply` | user at a terminal | the routes' own gates: the CLI sends the proof only when the person supplied it or a daemon that holds a key refused without it (see *The terminal, since* below) | `commands/session_watch.rs::with_key_if_wanted` |
  | `PUT /sessions/{id}/decision-settings`: sets the chat's decision-model monitors, whose `stop` ends a later turn and whose `steer` puts a framed note in front of the chat's model during a later turn | user; any holder of the daemon secret | `session_reach`; then on a daemon that holds a key the user-action proof, and on one that holds none the subagent rule (`DECISION_SETTINGS_SUBAGENT_NO_KEY`, the sentence of `SUBAGENT_CONTROL_NO_KEY`) | `routes/decisions.rs::put_decision_settings`, through `write_refusal` |
  | `PUT /sessions/{id}/decision-chat`: changes the question a decision chat asks of each message | user; any holder of the daemon secret | the same as the row above | `routes/decisions.rs::put_decision_chat`, through `write_refusal` |
  | `biorouter session monitors <id> add` with no reachable daemon: writes the same monitors into the shared session store | user at a terminal; a model with a shell, whose environment never carries `BIOROUTER_SERVER__SECRET_KEY`, so this is the path it takes | `check_local_reach` (the tier rule only), on any daemon | `commands/session_monitors.rs::local_manager` |

  The third row is a finding rather than a guard: a subagent's work can be cancelled on any daemon
  by a caller that holds the secret and reads the id from `GET /active_work`. It is the residual
  `session_reach.rs` already records, and this record does not widen it.

  The last three rows reach a chat's **later** turns, never the one in flight: a turn reads its
  chat's monitors once, when it starts. That is what separates them from `/interrupt`, whose
  refusal guards the running turn's in-memory queue, which only HTTP reaches. Steer monitors are
  therefore admitted on a keyless daemon (owner ruling, 2026-11-05), because a refusal at the route
  could not hold there: the local store path in the last row reaches the same settings with neither
  the secret nor the proof, on every daemon, so refusing the HTTP write would block only the person
  at the browser. The protection sits where the note is used, which covers every writer
  (`decision::monitor::steer_note`):

  - the monitor's name and question are quoted as JSON strings inside a `<decision-monitor>`
    frame, with every `<` escaped, and the note says they are not a message from the user;
  - the person sees each fire, with the question the agent was told
    (`decision::monitor::event_notice`), so a steer never redirects a turn unseen;
  - a subagent's chat is refused on a keyless daemon, matching this record's rule for that tab.

  `crates/biorouter-server/tests/decision_settings_no_user_key.rs` pins all three keyless answers
  (`a_browser_on_a_keyless_daemon_may_add_a_steer_monitor`,
  `a_browser_on_a_keyless_daemon_sets_a_decision_chats_question`,
  `a_keyless_write_never_reaches_a_subagents_chat`).

**Displaced alternatives.**

- *Keep the refusal, and explain it before the click (SD-8).* Rejected. SD-8 is for a control whose
  absence is safe to explain; this one is how a person ends a turn they did not want. A Stop button
  that says "unavailable here" is honest and still leaves the turn running.
- *Point the browser's Stop at `/agent/stop`.* Rejected. It cancels whatever turn is running rather
  than the generation the person saw, so a late click can kill a successor; it does not wait for the
  turn to settle and has no Stop-and-Send; and it evicts the agent. It would give the browser a
  blunter Stop than the desktop's, to route around a refusal that guards nothing.
- *Relax the routes on every daemon.* Rejected; see *Why not on every daemon*.
- *Admit `/interrupt` too, with the steer arriving unstamped.* Rejected in review; see the ⚠
  paragraph under *Why* and *Why not stamp the keyless steer `UserDirect` and admit it?*.
- *Admit `/interrupt` and refuse it with an empty `403` like the others.* Rejected. `biorouter
  session attach` reads an empty turn-control `403` as "this daemon holds a key" and prompts the
  person for one; on a keyless daemon that prompt asks for a credential that does not exist and
  then reports it as the wrong key. The refusal carries `STEER_NO_KEY` instead.
- *Admit plain Stop and refuse Stop-and-Send.* Rejected. The queue's "Stop and send" and a typed
  "stop" in a busy composer both cancel with a continuation, so this would leave half of the Stop
  controls refused, and a lease a person can mint must be a lease they can give up.

**Consequence to accept.** On a keyless daemon, a model running in a chat on that daemon that has
recovered the daemon secret can stop or settle a turn in any chat the reach gate admits it to — a
public chat always, and a private one by stating a private provider, which the header does not
authenticate (`session_reach.rs` records as much). It could already stop those turns through
`/agent/stop` or `workspace_close`, and put text in front of those chats through `/reply`; what it
gains over that is the exact generation semantics and the Stop-and-Send lease, not a new reach. It
is recorded rather than closed: on a daemon that cannot tell a person from a model, closing it
means a Stop button nobody can press. **Steering a running turn is the line this stops at**, for
the reason above.

**A daemon that is keyless by accident says so at startup.** Before this record, a desktop daemon
that came up without its key announced itself at the first click: Stop answered `403` and the user
complained. Now Stop works there, so the same misconfiguration is silent — a *weaker* daemon rather
than a visibly broken one. `read_user_action_digest` therefore reports **why** it holds no key
rather than returning one undifferentiated "none": stdin was a terminal, stdin closed with nothing
on it (`serve`'s `Stdio::null()`), a writer held the pipe open and wrote nothing inside the 2 s
bound, or the line was not a 32-byte hex digest. The last two are launcher faults and nothing
Biorouter ships does either on purpose, so their warning says so and says to restart. Every arm
names both consequences — what this daemon refuses, and what it now admits instead. The bound is
unchanged: nothing measured says the desktop launcher misses it, and what was missing was the
report, not the time.

**Not decided here.** An ordinary browser chat's steer control is still offered on a keyless daemon
and still refuses — its text falls back to the send queue, so nothing is lost, but SD-8's rule would
have it say so first. The terminal's half of this was closed since, below.

**Decided since, under SD-8.** This record left a subagent's tab in a browser offering a composer,
a steer and a Stop that all refuse, and said SD-8 required them to say so before the click.
Measuring it found the tab worse off than that — it did not open at all — and the whole case,
with what the interface now does instead, is written up in
[SD-8](#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click). Nothing
about the refusals above changed.

**The terminal, since.** `biorouter session cancel`, `attach` and `send` used to demand the
user-action key from the terminal before they sent anything, so against a keyless daemon they
refused locally the requests this record admits: the browser's defect, one client over. A terminal
cannot ask a daemon whether it holds a key, so each command now lets the daemon answer. It sends its
request without the proof, unless the person supplied the key on stdin (`--user-action-key-stdin`),
and asks the person for the key only when the answer is the empty 403 of a daemon that holds one;
then it sends once more, with the key. A refusal that carries a sentence, which is every refusal a
keyless daemon gives on these routes, is printed instead, because no key would change it.

- `attach` asks as it joins, with an empty steer: the gate answers before `/interrupt` reads the
  text, and empty text is refused before anything is touched. It cannot wait for the first real
  steer, because by then stdin carries the person's messages, and a hidden prompt would have to share
  it with them.
- `send` asks the same question after a refused `/reply`, because `/reply`'s own refusal for a
  subagent's session is an empty 403 on either kind of daemon and cannot say which kind this is.

Nothing is relaxed. The daemon stays the boundary, and every refusal the terminal reads is given
before the route touches the turn, so sending the request a second time cannot deliver anything
twice. A subagent's session still needs the proof. The raw key still comes only from the
terminal or from stdin, never from argv, the environment, config or logs, and it is now sent only
when the person supplied it or a daemon asked for it. Keeping the local refusal and rewording it to
say what to do was rejected, because it would ask the person whether the daemon holds a key, and
the daemon answers that itself. The shapes the terminal reads are pinned from the daemon's side, in
`routes::reply`'s keyed tests and in `tests/turn_control_no_user_key.rs`; the reader is
`key_verdict` in `commands/session_watch.rs`.

## SD-12 — A new chat starts on the operator's model without a proof, and nothing else does

**Ruling.** On a daemon that holds no user-action key — the one `biorouter serve` starts (SD-7),
or a `biorouterd` started by hand — `POST /agent/start` binds the operator's configured provider
to the new chat without asking for proof of a person, whether that provider is public or private,
**for as long as that configuration is still the one the daemon was launched with**. Five things
hold beside it:

- **The exemption is pinned to the launch configuration.** A daemon samples the
  capability-deciding configuration once, before any route is mounted, and the exemption applies
  only while the live values still match it. If any of them has moved, the bind is refused with a
  409 that names the key and says to restart the daemon. `biorouter_server::launch`.
- **A daemon that expected a key and did not get one keeps the refusal.** A launcher that hands
  over a digest declares so in the environment (`BIOROUTER_USER_ACTION_EXPECTED`), so
  "no proof can ever exist here" is distinguishable from "the proof went missing". The second is
  a fault to repair, and it keeps the pre-SD-12 behaviour — every private new chat refused, now in
  a sentence that says why — plus a startup `ERROR` naming the consequence.
- On that daemon, `POST /agent/update_provider` refuses every move onto a private model, whatever
  the chat runs on now. The configured model is the only private model a chat there can reach.
- A daemon that holds a key — the desktop application's — is unchanged. Its renderer sends the
  proof on every start, and a start that lacks it is refused as before.
- The browser interface states the host's configured model on the requests that reach into a chat
  (`X-Caller-Provider`), the way `biorouter session` already does from a terminal, so a chat its
  first reply made private stays reachable from the tab that started it.

**Why.** The configured model is the person's decision, made out of band. SD-1 already says the
tier that choice implies *holds for every session in that daemon*, and open question 24 of the
privacy plan already put the raise at the moment the choice is written — *a raise of every future
session*. A new chat taking that tier is the choice being honored, not a switch. DR-16 governs
raising a chat that exists, and a chat that did not exist a moment ago has nothing to raise.

> ⚠ **The first version of this record justified the exemption with a claim the tree contradicts,
> and the correction is the load-bearing part.** It said: *"`/agent/start` names no provider: it
> binds `BIOROUTER_PROVIDER`, which only a proven person may write over HTTP."* The HTTP doors to
> that key really are closed — `/config/set_provider` 409s on a keyless daemon, and `/config/upsert`
> and `/config/remove` both gate `privacy::is_capability_key` behind the proof — but **`config.yaml`
> is not an HTTP resource.** §9.5's general filesystem read/write deny, DR-14, is recorded
> **DEFERRED** in [privacy tiers, *"Did not ship"*](../security/privacy-tiers.md#what-shipped-and-what-did-not);
> the agent holds `developer__shell`; and `Config`'s value cache is keyed on a `FileStamp` it
> re-`stat`s on every read, so the file is reloaded live and the bind reads whatever it says **at
> request time**. A model with a shell on a keyless daemon whose operator had configured a *public*
> default could therefore write a private provider into that file and `POST /agent/start` to get a
> 200 and Private capability — unlocking `chatrecall` over private chats, private knowledge bases
> and an unfiltered Gate E roster with an extension set of its own choosing — where `main` answers
> 409. That is not the operator's choice being honored; it is the door's own text being rewritten by
> the thing the door constrains.
>
> So the exemption is **pinned** rather than re-derived per request. The bind still reads the
> configuration — an operator who edits the file and restarts is served, which is the whole point of
> restarting — but the *exemption* survives only while the capability-deciding values still match
> what this daemon started with. That makes SD-1's sentence true of the door rather than merely
> asserted near it, and it makes a model's ability to write `config.yaml` irrelevant here.

**What is pinned, and why that list.** `privacy::CAPABILITY_CONFIG_KEYS` verbatim —
`BIOROUTER_PROVIDER`, `BIOROUTER_LEAD_MODEL`, `BIOROUTER_LEAD_PROVIDER`, `OLLAMA_HOST`,
`LLAMACPP_EXTERNAL_HOST` and, since 2026-10-10, `BIOROUTER_MODEL`. The two retired lead keys stay
on the list because `config::retired_lead_worker` writes them into the default provider and model
at the next start, which runs before this pin is taken. Reusing the list `/config/upsert` already guards
is deliberate: `privacy::config_keys`'s scan of the tier-input files is what keeps it honest, so a
key that starts deciding capability is pinned here without anyone remembering to, and a second
hand-written list would be a third answer to a question that already has two agreeing ones.
⚠ **The provider's name alone would not have been enough:** `self_hosted_tier` reads `ollama` as
Private exactly while its host is loopback, so flipping `OLLAMA_HOST` moves the tier with
`BIOROUTER_PROVIDER` untouched — the same escalation through a different key.

`BIOROUTER_MODEL` was first pinned for a different reason, and until 2026-10-10 it was **not** a
capability key: no `tier()` implementation read the model name. It was pinned because
`/agent/start` binds *both* halves of the operator's declaration (`configured_new_session_provider`
requires the provider **and** the model), so the pin covers what the operator actually declared, and
it was chained onto the capability list by hand. Since 2026-10-10 it is a capability key in its own
right, because `ollama`'s `tier()` reads the model name: a cloud tag (`gpt-oss:120b-cloud`) is Public
even through a loopback `OLLAMA_HOST`, because Ollama forwards the conversation to ollama.com, so
with `BIOROUTER_PROVIDER=ollama` writing the model moves the tier in both directions, exactly as
`OLLAMA_HOST` does. An unproven upsert or remove of it is refused like `OLLAMA_HOST`'s, the pinned set
is the capability list with nothing added (`launch::pinned_config_keys`), and
`privacy::config_keys`'s `the_model_key_is_a_capability_key_exactly_while_a_tier_reads_the_model`
ties the classification to that read.

On a daemon with no key, asking for the proof can only refuse everyone. The 2026-09-10 QA run
measured it: with an institutional model configured, every new chat on a `serve` daemon was
refused 409, in a sentence written for a model that pointed at a model picker SD-1 disables, and
the interface showed nothing at all. A control nobody can pass is not a boundary; it is the
product not working.

The other two halves close what the exemption would otherwise open. Without the rule on
`/agent/update_provider`, a chat bound to the private default could be moved to a different private
model — `Private → Private`, which DR-16's raise predicate calls sideways and allows — that nobody
configured. Without the capability statement, the tab that started a chat lost it after one reply:
the reply makes the chat private (the classification ratchets on the turn, never on the bind), and a
keyless daemon reaches a private chat only for a caller whose stated capability covers it. Measured:
the chat's next request answered 403 with nothing stated, and 200 with the host's provider stated.

**Why not on every daemon.** On a daemon that holds a key the proof costs the person nothing — the
renderer attaches it to every start — and it still refuses a caller that cannot present it. That
includes a model holding the daemon secret, which AR-11 found recoverable and which could otherwise
mint a private-capability chat through `/agent/start` with an extension set of its own choosing.
Relaxing the gate there buys the person nothing and gives that model something.

**Who can do this, and what else reaches the same place.** The two questions every privacy
control answers in writing ([privacy tiers §3.1](../security/privacy-tiers.md)):

- *Who can initiate it.* On a keyless daemon, anything holding the daemon secret: the person in
  the browser and, indistinguishably, a model running in a chat on that daemon that has recovered
  the secret. Both get the configured model and nothing else.
- *What else reaches a chat running on the configured private model:*

  | Door | Proof asked | Changed here |
  |---|---|---|
  | `workspace_open { new: … }` — binds the machine default through `restore_provider_from_session` | None, on every daemon (privacy tiers, "Did not ship") | No |
  | `POST /agent/restart` on a row that names no provider — `restore_provider_from_session` falls back to the configured default | None | No |
  | An app session's creation bind (DR-21) | None, deliberately | No |
  | `POST /agent/update_provider` onto a private model | The proof; on a keyless daemon, refused outright | Yes |
  | `POST /config/set_provider`, and `/config/upsert` or `/config/remove` on a capability key | The proof (SD-1, open question 24) | No — the configured model stays the operator's to choose |

**Displaced alternatives.**

- *Keep the refusal, and explain it in the interface.* Rejected. SD-8's explanation is for a
  control that can never work; this one is the product's core. A `serve` deployment whose only
  model is institutional would be a chat application that cannot chat.
- *Exempt every new chat, whatever provider it asks for.* Rejected. The operator's choice is what
  makes the bind legitimate, so a provider the request picked would be a switch. `/agent/start`
  names none today, and a field that ever let it name one must not inherit this exemption.
- *Exempt the configured model on every daemon.* Rejected; see *Why not on every daemon*.
- *Leave the justification as written and record the hole in the consequences.* Rejected. It would
  have meant writing down that this door grants Private capability to anything with a shell — a
  statement that is true and that nobody reading the ruling would expect from it. The cost of
  closing it is one configuration comparison per new chat.
- *Bind the launch snapshot itself and never read the file again.* Rejected, though it is the
  narrower rule. It also makes a **deliberate** operator edit silently ineffective: the daemon would
  keep serving the old provider with nothing to say about it. Pinning the exemption rather than the
  binding fails loudly instead, and names the key that moved.
- *Treat a desktop daemon whose key never arrived as a keyless deployment.* Rejected — Finding 3 of
  the 2026-09-12 review. `UserActionProof::NoKeyInstalled` means only *"this process read no valid
  32-byte digest off stdin"*, which a desktop spawn satisfies when `userActionKey` is undefined
  (`stdin` is `end()`ed empty, so `hex::decode("")` yields an empty vector that is not 32 bytes) or
  when the daemon's bounded 2s stdin read times out. On `main` that degradation was loud and safe.
  Letting it inherit the exemption would have turned a repairable fault into a silent relaxation
  announced by one `WARN` in a log nobody reads. The launcher declares its intent instead, which is
  the only signal that can tell the two apart, and the declaration can make this daemon *stricter*
  only — so reading it from the environment is safe even though the model can see it.
- *Let a keyless daemon treat its configured model as the capability of any request that states
  none.* Rejected. An absent header resolving to Public is the fail-safe the reach gate is built on,
  and a default that raised it would speak for every caller rather than for the client that says
  what it runs.

**Consequence to accept.** On a keyless daemon whose configured model *is* private, a model running
in a chat on that daemon — a public-model chat resumed from the shared session store — that has
recovered the daemon secret can start a private-capability chat through `/agent/start` with
extensions it chose, and can reach private chats by stating the host's provider. It could already
do the first through `workspace_open { new }`, and the second by spelling a provider name (the
header is not authentication, as `session_reach.rs` records); and the filesystem read-deny that
would stop it carrying anything back out did not ship. It is recorded rather than closed: on a
daemon that cannot tell a person from a model, closing it means refusing the person. What the pin
changes is that this is now confined to the tier the operator *launched* the daemon on — a public
deployment cannot be turned into a private-capability one from inside a chat.

⚠ **And the pin is not DR-14.** It closes one door's stated guarantee, not the general property a
reader might take from it. A shell is still a shell: a model that can write `config.yaml` can read
the session store (`~/.config/biorouter/sessions/`) and the knowledge bases
(`~/.config/biorouter/knowledge/`) as ordinary files, and can start a second `biorouterd` of its
own with any configuration it likes. The privacy barrier is safety before it is security — it stops
mistakes reaching the wrong model — and on a machine where DR-14 is deferred, the part of this door
worth guarding is the Gate C / Gate E *roster*: private connectors (UCSF OMOP, CDW, SPOKE) whose
credentials live in the operating system's credential store rather than on disk. That is what the
pin protects, and it is the honest scope of the claim.

And one visible change: a browser tab on a host configured with a private model now opens private
chats started in the desktop application on the same machine, which it was refused before. That is
the reach rule — *the caller's capability must be at least the chat's classification* — admitting
it, exactly as it admits `biorouter session` configured with the same model. On a host configured
with a public model nothing changes, and private chats stay out of the browser's reach.

## SD-13 — `biorouter web` serves no transcripts, and opens no private chat it did not start

**Ruling (2026-09-11).** The deprecated `biorouter web` command no longer serves
`GET /api/sessions` or `GET /api/sessions/{id}`. The one way into a chat it keeps — a WebSocket
message, which runs a turn in whichever chat it names — is judged before anything touches that
chat. The page is a **public** caller, except in a chat this server started itself through
`GET /`, where it holds the tier of the provider the server was started on. A chat it may not
reach is refused with one sentence, identical for a private chat and for an id that names
nothing.

**Why.** Both routes predate the privacy tiers (issue #56) and never learned them. The list
returned every user and scheduled chat on the machine with its title and working directory; the
transcript route returned any chat's full conversation, private ones included. The only
credential in front of them was the page's own, and it held nothing back:

- **Without `--auth-token`** — the default, and all a loopback bind requires — the auth
  middleware lets every request through, so anything that can reach the port reads every chat.
  A model with a shell does it with `curl`.
- **With `--auth-token`**, the token is a command-line argument. Any process running as the same
  user reads it with `ps -axww -o args` (measured on macOS), and on Linux `/proc/<pid>/cmdline`
  is readable by every user unless `/proc` is mounted with `hidepid`. That is
  [AR-11](../security/privacy-tiers-execution-plan.md#ar-11--amended-by-dr-17--the-daemons-own-api-secret-is-recoverable)'s
  recovery of the daemon's secret, through a channel that is more open than the environment.

The page read the transcript route for a message count and a tab title, and never read the list.
Gating them would have kept two routes nobody needed, so both were deleted.

The WebSocket could not be deleted, because it is the chat; it is gated instead. It was the
larger way in, and it was open as well. A message naming a private chat started anywhere else
ran a turn there — Gate B rebinds the one shared agent to the private model that chat's row
names — and streamed the reply, which can quote the whole conversation, back to whoever held
the socket. That is the daemon's `POST /reply` under another name, and `/reply` heads the
daemon's gated list because it dominates every read route. Deleting the transcript route alone
would have closed the smaller way in and left this one.

**How the page's capability is decided.** Nothing on the socket names the model or the person on
the other end, so the page is a public caller, which is also how the daemon treats a caller that
states no capability. A chat this server started is the exception, reached at the tier of the
provider the server was started on. Without it, a server on a private model would give one reply
per chat: the first reply ratchets the chat to private, and the next message would be refused.
On a public model the exception changes nothing, so a chat this server started that was taken
private somewhere else is refused like any other.

**Displaced alternatives.**

- *Gate the two routes: list public chats only, and refuse a private transcript.* Rejected. It
  keeps a list nothing reads and a transcript the page never showed, and every route kept is one
  more place the reach rule has to be right.
- *Give the page the server's tier for every chat.* Rejected. On a private model, any process
  that can reach the port — a public-model chat's shell included — would reach every private
  chat on the machine without stating anything. The daemon's residual at least requires the
  caller to name a private provider.
- *Refuse every private chat.* Rejected. It breaks the command on the second message of every
  chat for exactly the operator who chose a private model.

**What this is NOT.** It is not authentication. The page's credential is still within any local
process's reach — served to whoever can reach the port without `--auth-token`, read from argv
with it — so a local process can still drive public chats and the chats this server started, as
it could before; issue #47 is unchanged. Nothing that was refused before is permitted now: the
change removes two routes and refuses turns, and grants nothing.

**Consequence to accept.** A chat is known as started here only for the life of the process.
After a restart it counts as started elsewhere, and a private one must be continued in the
desktop app. The page also stops showing "Session resumed: N messages loaded", because that
count came from the transcript route. Implemented in `crates/biorouter-cli/src/commands/web.rs`
(`turn_reach`, `page_capability` and `refuse_turn_unless_reachable`) and pinned by that module's
tests, three of which drive the real router and WebSocket handler over a socket, against a real
session store.

### The same page reflected the URL into script context

**Ruling (2026-09-11).** `GET /session/{name}` no longer writes anything into a `<script>` body.
The two values the page needs to boot — the chat's id and the WebSocket token — are written as
HTML attributes on a `<div id="biorouter-boot">` and read back through `dataset`. The response
carries a `Content-Security-Policy` whose `script-src` is `'self'`, and the template it is built
from carries no inline event handler for that policy to refuse.

**Why.** The handler built the page like this:

```rust
"<script>window.BIOROUTER_SESSION_NAME = '{}'; …</script>", session_name
```

`session_name` is a path segment, so it is whatever the sender typed — behind no credential at
all on the loopback bind that requires none. A `'` ended the string literal and a `</script>`
ended the element. `GET /session/</script><img src=x onerror=…>` was served back as:

```html
<script>window.BIOROUTER_SESSION_NAME = '</script><img src=x onerror=alert(1)>…
```

On this page that is not defacement. The injected script runs on the server's own origin, reads
`data-ws-token` out of the very document it was injected into, opens `/ws` with it, and sends a
message to an agent that holds `developer__shell`. WebSockets are not subject to the same-origin
policy, so that token is the only thing standing between a drive-by page and the socket — and the
injection is handed it. One link the operator clicks is remote code execution as the operator.

**Displaced alternatives.**

- *HTML-escape the value inside the `<script>`.* Rejected, and it is the trap: the HTML parser
  does not decode entities inside `<script>`, so `&lt;/script&gt;` reaches the JavaScript parser
  verbatim and nothing has been neutralised. A fix that looks right and is not.
- *Serialize it as JSON into a `<script type="application/json">` block.* Rejected. `serde_json`
  escapes for JSON, which says nothing about HTML: it leaves `<` and `/` alone, so a value
  holding `</script` still ends the element. It would need a second, HTML-specific escape on top
  — which is the attribute answer with an extra step.
- *Validate the id's shape and 404 anything else.* Rejected as the primary fix. It is a guess
  about a format that has changed before, it would refuse ids this route currently serves, and a
  correct escape does not need it. Nothing stops it being added later as depth.

**What this is NOT.** The `Content-Security-Policy` is depth behind the escape, not the fix. It is
what makes the *next* missed sink on this page inert, and it is why `index.html`'s suggestion
pills bind their handlers in `script.js` — an inline `onclick` is exactly what `script-src 'self'`
refuses, so the two move together or neither does.

**Also fixed, same page, same class.** Four holes in `static/script.js` put model-controlled text
into `innerHTML` unescaped: a tool's name (twice) and a tool call's arguments through
`JSON.stringify` (twice). A prompt injection in a file the agent reads reaches all four. They are
escaped now; `escapeHtml` is adequate for them and only because every one sits in element content
rather than in an attribute value, which it does not escape for.

**Also closed: no other origin may read the page the token is in.** `build_cors_layer`
allow-listed `http://localhost:3000`, `http://127.0.0.1:3000` and this server's own origin
whenever no `--auth-token` was passed. Without a token the auth middleware lets every request
through, so a cross-origin `fetch` of `/session/…` that the browser permits *reads the page* — and
`data-ws-token` is in it. From there: open `/ws` with the token, which CORS does not govern, and
send a message to an agent holding `developer__shell`. **That is the same capability the
reflection above gave, by a different route**, so escaping one and leaving the other would have
closed the sink and left the outcome. No origin but the server's own is granted a read now.

The grant's shape is worth recording, because it looks harmless until the port moves. `--port`
**defaults to 3000**, so on a default run all three entries are this server and the allowance
means nothing. On any other port it hands `http://…:3000` — a frontend dev server, or a page the
operator was talked into opening — read access to a chat page on, say, `:8080`. `--port 8080` is
one of this command's documented invocations.

**Displaced alternative: keep the allowance behind an opt-in flag.** Rejected, and the reason is
this record's own first half. The two routes a cross-origin browser client could have wanted,
`/api/sessions` and `/api/sessions/{id}`, are the ones deleted above; what is left is the page,
`/static/*`, a static `/api/health` and the WebSocket, which CORS does not govern. Nothing in the
repository reads any of it from another origin — `scripts/test_web.sh` uses `curl`, which ignores
CORS entirely. An opt-in would therefore be an opt-in to the token leak and to nothing else.

**What this leaves.** The token is still in the page, because the page needs it; what changed is
that no other origin is told it may read that page. The remaining ways to it are same-origin
(where the question does not arise) and local process inspection, which is issue #47 and unchanged.

### The socket itself gets an origin check, and its token is no longer optional

**Ruling (2026-09-11).** `websocket_handler` refuses a handshake whose `Origin` is not this very
server, and checks the socket token on **every** path rather than only when `--auth-token` is
absent. `handle_web` always generates that token, and an empty expected token is refused outright.
An empty `--auth-token` is rejected at argument-parse time.

**Why the origin check.** `/ws` is the chat: a message on it runs a turn and streams the reply.
CORS does not govern a WebSocket handshake, so a page on *any* origin that held the token could
drive an agent carrying `developer__shell` — classic cross-site WebSocket hijacking. The tree's
other two upgrade sites, `routes/workspace.rs` and `routes/apps.rs`, have had such a check all
along; this one had none on any path. Closing the reflected XSS above on the grounds that the
injected script could read the token and drive the socket, while leaving the socket reachable from
any origin, would have closed the sink and left the capability.

The rule is the **strict core** of the daemon's `routes::origin_matches_host` — the `Origin` must
match this request's own `Host` — with neither of that helper's exceptions:

- **No `is_local_origin` widening.** PR #233 is removing exactly that from the daemon's socket
  gates ("`is_local_origin` is the CORS rule now and nothing else; do not hand it back to a
  socket"), and here it would re-open the allowance closed immediately above, by admitting a page
  on `localhost:3000`.
- **No `file://` and no declared-renderer origin.** Those exist for the Electron renderer, which
  reaches the daemon from another local origin. This server serves its own page from its own
  origin and has no such client, so an opaque origin is refused like any other.

⚠ **It is a duplicate of that rule, not a call to it, and that is a crate boundary rather than a
preference.** `biorouter-cli` does not depend on `biorouter-server` — SD-7 is why `serve` *spawns*
`biorouterd` instead of linking it — so the rule is mirrored, exactly as `token_matches` already
mirrors the daemon's `secret_matches` in this same file. If the two ever need to be one symbol, the
move is into the `biorouter` core library that both already depend on; adding a
command-line-interface-to-server dependency to share a six-line comparison would undo SD-7.

A client that sends no `Origin` is still let past this gate, as the daemon's gates let one past: it
is a non-browser client, and the token guards it.

⚠ **Why "make the token check unconditional" is a trap on its own.** The check was skipped whenever
`--auth-token` was set, and `handle_web` made `ws_token` the empty string in exactly that mode —
so the skip was load-bearing. `token_matches("", "")` is `true`, which means deleting the `if`
without also changing the generation would have admitted **every** socket while reading like a
tightening. The generation is unconditional now, the check is unconditional, and an empty expected
token is refused, so the pair cannot be half-fixed.

**And an empty `--auth-token` is not a token.** `Some("")` satisfied the network-exposure guard, so
`--host 0.0.0.0 --auth-token ""` bound to every interface; `auth_middleware` would then admit
anyone who sent `Authorization: Bearer ` with nothing after it. The one check whose entire job is
to insist on protection was satisfied by its absence. `cli.rs` refuses an empty or whitespace-only
value at parse time, and `validate_network_auth` treats one as absent as well, because
`handle_web` is a public function and the guard must not rely on its caller having been careful.

**Sequencing.** This record's reach gate keys on a session **id**. PR #264 establishes that ids
were being reissued after a delete and adds a high-water allocator; until it lands, a reissued id
defeats the gate. #264 merges first.

**The standing recommendation.** This command is deprecated in favour of `biorouter serve`, which
serves the real interface. Every hole above lives in a page nothing else uses, and deleting the
command would close all of them permanently and retire this record's whole surface with it.

---

## SD-14 — The shell is served only to a navigation, while apps share its origin

**Ruling (2026-10-09).** The shell (`GET /` and every path that falls through to it) is refused
with a `403` and no body worth reading to any request whose Fetch Metadata says it is not a
document navigation: `Sec-Fetch-Mode` other than `navigate`, or `Sec-Fetch-Dest` other than
`document`. That covers `fetch('/')`, an `<iframe>` or `<object>` of `/`, and a `<script src>`.
A request that carries neither header is served as before. The shell's response also carries
`Content-Security-Policy: frame-ancestors 'none'`, `X-Frame-Options: DENY` and
`Cross-Origin-Opener-Policy: same-origin`. Implemented in `routes::web_ui::index`, on the shared
predicate `auth::is_document_navigation`.

**Why.** The shell embeds the daemon's secret, and its cookie is `Path=/`, so it rides along on
every request to this origin. Every application this daemon serves lives on the same origin,
and an app's code is written by an agent, so an app's script could `fetch('/')` and read the
secret out of the document. With it, the page could call any API route from the person's browser,
with the served cookie's operator standing (SD-10) attached, and send the secret off the machine
by navigating, which no content policy governs. A drafting chat with its shell switched off, or a
prompt-injected build, reached more through the app than it could itself.

**What each piece closes.** Script cannot set Fetch Metadata, so a fetch or a frame of the shell
is told apart from opening it. `frame-ancestors 'none'` stops a frame even where Fetch Metadata is
missing. The opener policy puts the shell in its own browsing-context group whenever it is opened
by, or opens, a page without that policy, which every app page is, so an app that opens `/` in a
popup gets a handle it cannot script.

**Displaced alternatives.**

- *The same opener policy on app pages.* Rejected. Two pages of one origin with the same policy
  share a browsing-context group, so the shell's isolation from apps would be undone.
- *Keep the secret out of the document, in a session only the shell may use.* Rejected for now.
  Nothing on one origin tells the shell's document from an app's, and a cookie's path is not a
  boundary between them.

**Consequence to accept.** These are defence in depth on one origin, not isolation. An app page is
served with its own opener policy, `noopener-allow-popups`, so one app that opens another's page in
a popup gets a closed handle too (measured in Chrome, 2026-10-10, along with every refusal above). A
browser that does not know that value treats it as `unsafe-none`, and there the popup is readable;
and every app shares one `localStorage`. Serving apps on an origin of their own (a second listener
on `serve`, or `http://<id>.localhost:<port>` on loopback) is the follow-up that closes both. Any client of the shell that sends Fetch Metadata and is not a document
navigation is refused; the interface itself fetches no path that falls through to the shell.

**All of it needs a secure context (2026-10-10).** A browser sends Fetch Metadata only to an
address it treats as secure, and it ignores `Cross-Origin-Opener-Policy` everywhere else. On
`biorouter serve --host 0.0.0.0` opened at its plain-HTTP LAN address, an app's `fetch('/')`
arrives with no `Sec-Fetch-*` header, and a popup stays scriptable (a reviewer measured both in
Chrome). The shell and every app surface (page, assets, socket, models, run state, figure frame)
therefore refuse browser credentials at a plain-HTTP network address. Blocking only new app loads
is insufficient: an old app tab may remain open through an update and fetch the secret-bearing
shell. Both the cookie-bearing shell load and its token exchange now require loopback,
`localhost` or a name under `.localhost`, or HTTPS forwarded by a TLS proxy with the browser's
Fetch Metadata preserved (`auth::reached_over_a_secure_context`). `X-Forwarded-Proto: https` alone
is refused because old HTTP page code can forge that header; it cannot forge `Sec-Fetch-Mode` or
`Sec-Fetch-Dest`. (Amended 2026-10-16 by [SD-15](#sd-15-behind-a-reverse-proxy-at-the-root-or-under-a-path):
the forwarded case no longer asks for `X-Forwarded-Proto` at all. The metadata was always the
evidence, and requiring the header beside it refused real proxy chains.) Refusals give SSH tunnel or TLS guidance and carry no secret. Explicit secret-header
API callers remain supported. Missing headers remain accepted on loopback for non-browser clients,
so an engine that sends no Fetch Metadata at all (Safari before 16.4) is still not isolated there;
such engines are refused through a non-loopback HTTPS proxy. Per-app origins remain the complete fix.

---

## SD-15: Behind a reverse proxy, at the root or under a path

**Ruling (2026-10-16, issue #402).** Four changes, taken together because one deployment needed
all four: JupyterHub, where each person's server is reached at
`https://hub.example.org/user/<name>/proxy/<port>/` through a TLS terminator,
configurable-http-proxy and jupyter-server-proxy.

1. **The browser says whether an address is secure.** A request whose `Host` is not loopback
   counts as reaching a secure address when the browser attached Fetch Metadata to it
   (`Sec-Fetch-Mode` and `Sec-Fetch-Dest`). `X-Forwarded-Proto` is no longer part of that decision
   (`auth::reached_over_a_secure_context`). A WebSocket handshake, which carries no Fetch Metadata
   in Chrome wherever the page is, counts when its `Origin` is `https`: the page that opened it is
   at a secure address, and script can set neither `Origin` nor `Upgrade`.
2. **The interface works under a path prefix that a proxy strips.** `npm run build:web` builds
   the bundle with a relative base (`--base ./`), and the daemon writes `<base href>` into the
   shell, naming the mount relative to the path each request landed on
   (`routes::web_ui::mount_href`): `./` at the mount, `../` one directory below it. The renderer
   takes its API and interface endpoint addresses from the same base (`renderer.tsx`). The token
   exchange moves the browser to that relative address rather than to `/`. SD-4 is superseded.
3. **`biorouter serve --public-url <address>` names the address a browser uses.** `serve` prints
   that address as the one to open, with the access token where SD-9 allows the banner to print it. The daemon admits its origin on the WebSocket gates
   (`routes::PublicUrl`, `UpgradeOrigin::is_this_daemons`) and scopes the session cookie's `Path`
   to its path. `BIOROUTER_PUBLIC_URL` in the shell is read when the flag is absent. The address
   must be `https` unless it names this machine, and only a daemon that serves the interface reads
   the variable, because the desktop application hands its daemon its whole environment.
4. **Applications work under the prefix too.** An app's page is served with `<base href="./">`
   (it is only ever served at `/apps/{id}/`), its launch link moves the browser to `./`, and its
   access cookie carries no `Path`, so the browser scopes it to the address it redeemed the link
   at. The App SDK reads the prefix off its own page's address, in front of `/apps/{id}/`, for its
   agent socket, its REST calls and its figure frames; a page without that segment (an export's
   own) derives what it always did.

**Why.** Version 1.93.0 refused every JupyterHub deployment of `serve`, and lost the path prefix
support that 1.89 had (issue #9).

- The secure address check of SD-14 required `X-Forwarded-Proto: https` beside the metadata. In
  JupyterHub's chain, configurable-http-proxy appends its own scheme after the TLS terminator's,
  so the daemon reads `https,http`, whose last value is `http` (`routes::request_scheme` reads the
  last value). JupyterHub's documented nginx configuration sends `X-Scheme` and no
  `X-Forwarded-Proto` at all. In both cases the browser had sent Fetch Metadata and was told to
  use "a TLS proxy and a current browser that sends Fetch Metadata", which it was doing. The
  header added no protection. The Fetch Metadata specification has a browser attach these
  headers only to a potentially trustworthy URL (https, or loopback), and script cannot write a
  `Sec-` header, so the metadata alone answers the question the check asks. The header only made
  the answer depend on how each hop of a proxy chain was configured.
- SD-4 dropped the prefix because the root base bundle bakes `/assets/...` into its HTML,
  JavaScript and stylesheets, and supporting a prefix meant rewriting all three. A relative bundle
  holds no such URL: Vite resolves its chunks against `import.meta.url` and its fonts against the
  stylesheet. What a relative bundle could not do alone was load on a path that is not the mount,
  since every unmatched path falls through to the shell; that is why the bundle was root base.
  The `<base href>` closes that. It needs no configuration, because a proxy that strips a prefix
  leaves the part of the path below the mount unchanged, so the distance back up is the same on
  both sides of the proxy.
- Every app surface asks the same secure address question, and an app's agent socket is a
  WebSocket, so behind any HTTPS proxy every app opened and then said "No Biorouter backend". The
  app's page, cookie and SDK also named `/apps/{id}/` from the root, which under a prefix sent
  them to the proxy's root.
- The live views connect over a WebSocket whose gate compares the page's `Origin` with the `Host`
  and the scheme from `X-Forwarded-Proto`. Through the same chain that comparison refuses the
  interface's own socket, so the page loads and every live view stays empty. Chrome sends no Fetch
  Metadata on a WebSocket handshake (measured 2026-10-16), so the browser cannot vouch for the
  socket the way it does for the page. An address the operator declares can.

**Displaced alternatives.**

- *Read the first `X-Forwarded-Proto` value, or accept `https` anywhere in the list.* Not needed
  for the page check, which asks no proxy header now. For the socket check it would reverse the
  reading recorded on `routes::request_scheme` on the strength of one proxy's behaviour, where the
  declared address depends on none.
- *Read `X-Forwarded-Prefix`.* Some proxies send it and most do not, and the relative bundle does
  not need the prefix. The cookie path, the one thing that does, comes from the declared address.
- *Restore the rewriting the retired `biorouter-headless` did.* Rejected for the reasons SD-4
  gives.

**Consequences to accept.**

- The proxy must strip the prefix before forwarding. A proxy that forwards `/prefix/...` unchanged
  reaches the shell fallback, and the assets it asks for miss.
- The address is opened with its trailing slash, because the relative bundle resolves against it.
  `serve` prints it that way. Opened as `https://hub.example.org/prefix` with no slash, the browser
  asks for the assets one directory up, unless the proxy redirects to the slash first.
- Without `--public-url`, a chain whose `X-Forwarded-Proto` does not end in `https`, or a proxy
  that rewrites `Host`, still loads the page and still refuses the live views' socket. The
  troubleshooting entry in [browser access](browser-access.md#troubleshooting) says to pass the
  flag.
- The session cookie is scoped to the declared path only. Without `--public-url`, a token cookie
  is set at `/` on the proxy's hostname, as it always was. With `--no-token`, as JupyterHub
  deployments use it behind the hub's own login, there is no cookie at all.

---

## SD-16: A keyless daemon makes no chat public by a decision model unless its operator allows it

**Ruling (2026-11-10, with
[DR-33](../security/privacy-tiers-execution-plan.md#dr-33-a-chats-decision-models-count-toward-its-tier-and-its-least-private-model-sets-it)).**
A chat is as private as its least private model, its decision models included, so a person who
chooses joey-1 on Baseten for an empty Versa chat makes that chat public. On a daemon that holds no
user-action key (the one `biorouter serve` starts, or a `biorouterd` started by hand), that act is
refused by default:

- Every settings save, phase-gate write, `POST /agent/start` with `decisionSettings`, and workflow
  seed whose tier effect is `becomesPublic` is refused with 403 and saves nothing: "This server
  can't make a chat public by a decision model; the person who runs it can allow that with
  `biorouter serve --allow-public-decision-models`. Nothing was saved." A refused start discards
  its chat.
- `biorouter serve --allow-public-decision-models` allows it. `serve` passes it to the daemon as
  `BIOROUTER_ALLOW_PUBLIC_DECISION_MODELS=1` and removes the variable otherwise, so a value the
  operator's shell happens to export never reaches the daemon. The daemon reads it once at launch
  and pins it with SD-12's launch configuration (`biorouter_server::launch::allows_public_decision_models`),
  so a shell that later edits the environment or `config.yaml` changes nothing. Only `1` or `true`
  allows it. With it, the write still needs `acceptPublicDecisionModels: true`, which the browser
  sends only after showing the person "This chat will be public: joey-1 runs on Baseten." When
  the operator passed the flag, `serve` says so when it starts: "A person in the browser may make
  a new chat public by choosing a public decision model (such as one on Baseten) before its first
  message."
- The browser learns it before the person reaches for the model (SD-8): on a daemon that does not
  allow it, every public decision model whose choice would make the chat public carries the picker
  reason "This server doesn't allow public decision models in a private chat." in
  `GET /decisions/models`, so the Monitors and gate dialogs offer it disabled.
- Removing the last public name, which makes the chat private at its next message, needs no
  operator flag and no confirmation. It stays behind the reach gate (SD-11), because a raise is
  the safe direction.
- A daemon that holds a key is unchanged by this record: there the person's proof plus the flag
  admit a lowering, and the variable is never consulted.

**Why.** SD-1 guarantees that the tier the operator's choice of model implies holds for every
session on a `serve` daemon, and SD-12 pins `CAPABILITY_CONFIG_KEYS` at launch so that nothing but
the operator can move it. A lowering by a decision model is a per chat way around that guarantee
that the pin does not cover: it changes a chat's capability through `extension_data`, not through
a configuration key. On a keyless daemon no request can carry proof of a person, and a model with a
shell recovers the daemon secret with `ps eww`, so the confirmation flag alone would be something
an agent can send. The operator's flag is the one statement on such a daemon that only the person
running it can make.

**Displaced alternatives.**

- *Admit a lowering on a keyless daemon with the confirmation flag alone.* Rejected: the flag is
  a body key, and any holder of the secret can write it.
- *Never allow it on a keyless daemon.* Rejected: a JupyterHub deployment of `serve` with a Versa
  default and a Baseten key is exactly the configuration the owner asked for, and the person who
  runs the server can decide that for their own deployment.
- *Read the operator's choice from `config.yaml`.* Rejected for the reason SD-12 pins its keys: the agent can
  edit that file.

**Consequences to accept.**

- On a default `serve` daemon a Versa chat can use only decision models on this computer.
- With the flag, any holder of the daemon secret can make an empty chat public by naming a
  public decision model, with the flag. That is the same standing a holder of the secret has for
  every other write on a keyless daemon (SD-11), and the chat holds no content when it happens:
  the record is admitted only on a chat with no message, or one the person declassified.
  The residual this leaves, reviewed on 2026-11-11 and accepted: an agent in one chat that
  recovers the secret can make another empty chat public while the person has it open, and the
  person may then type into it without having chosen that. The chat's header and model chip say
  it is public from the moment the write lands, and nothing it held before was exposed. Tying the
  lowering to a caller that states it owns the target chat was considered and not built, because
  a holder of the secret can state that too.

---

## SD-17: App pages turn the microphone off; the grant still belongs to the origin

> **First part (2026-11-05).** The header ruling landed before a served page could ask for the
> microphone. The browser dictation ruling below completes this record with PR-21.

**Ruling.** Every document an application serves carries
`Permissions-Policy: microphone=(), camera=(), display-capture=()`: the app's page and its build
failure page (`routes::apps::app_page_response`), every file under its `dist/` and `assets/`
(`with_app_file_csp`), its figure frame (`figure_frame`) and its launch bounce (`launch_bounce`).
The value is the constant `APP_PERMISSIONS_POLICY`. The shell (`routes::web_ui::index`) carries
`Permissions-Policy: microphone=(self)`. The header governs each of those documents and the frames
it holds. It does not take the person's grant away from the origin, so it does not, by itself,
keep an app from recording on that grant: see the first two consequences below.

**Why.** Dictation on `biorouter serve` asks the person's browser for the microphone from the
shell. A browser remembers that permission for the origin, not for the page, and every app this
daemon serves is on the shell's origin (SD-14), running code an agent wrote. With no policy, an
app page could call `getUserMedia` in its own document and record on the person's grant to the
shell without a prompt, as soon as that grant is a lasting one. `Permissions-Policy` is the
control that acts per document inside one origin: a document whose policy turns a feature off
cannot use it whatever the origin's permission says, and neither can any frame it holds. It does
not follow a popup the document opens, which is a new top level document with a policy of its own.
So the header closes the direct path, the one any app page would reach for first, and leaves the
grant where the browser keeps it. The camera and screen capture are off in the same header
because no app uses them, and an origin wide grant for either would reach agent written code the
same way.

**What each piece does.**

- On an app's page, its `assets/` documents and every frame they hold, Chromium rejects
  `getUserMedia` with `NotAllowedError`, while the shell on the same origin, under the same
  grant, still records. `ui/desktop/tests/e2e/serve-app-microphone.spec.ts` checks exactly that
  against a real `biorouter serve`. A second test there, labelled SD-17 residual, pins the popup
  path below as it is today, so a change that closes it has to flip that test on purpose.
- The figure frame is sandboxed to an opaque origin and inherits the policy of the app page that
  frames it. Its own header covers the case where something opens it at the top level.
- The launch bounce runs no script. It carries the header so that no document under
  `/apps/{id}/` answers without it.
- On the shell, `microphone=(self)` is the browser's default written out: the shell is the page
  that asks, and no frame of another origin may.
- A test in `routes::apps` reads the file and fails when an item there answers with HTML (a
  function or `impl` block that names `text/html`, axum's `Html`, or `mime_for`) and does not send
  `APP_PERMISSIONS_POLICY`, directly or through `app_page_response` or `with_app_file_csp`.

**Displaced alternatives.**

- *`microphone=(self)` on app pages.* `self` is the shared origin, so it grants exactly what the
  header is there to withhold.
- *Rely on the content security policy as it stands.* It governs what a page loads and runs, not
  the permissions it uses. An app page's `default-src 'none'` does not stop `getUserMedia`.
- *Serve each app on an origin of its own first.* That is the complete fix SD-14 names, and it
  would close the residuals below too. It changes the cookies, the launch link, the App SDK and
  the proxy setups of SD-15, so the headers come first.

**Consequences to accept.**

- In Chromium, a same-origin popup that an app page opens does not inherit the app's policy, so
  the page can record on a lasting grant through it (measured in Chrome 157, 2026-11-05). From
  the app page, `window.open('about:blank')` followed by
  `getUserMedia({ audio: true })` on the popup's `navigator` returns a live audio track, and the
  popup reports that its policy allows the microphone. The same works for a popup to any document
  this origin serves without the header, such as `/status`, the shell's refusal page, a JSON route
  like `/apps/{id}/models`, or the app refusal page in `auth.rs`. A real app gets the user
  activation `window.open` needs from any click. No response header closes the `about:blank`
  case, because no response makes that document; per app origins do. A content security policy
  `sandbox` on app pages without `allow-popups` would block this path, but it also breaks the
  links the App SDK opens with `target="_blank"` (`agent_drafter/templates/sdk.ts`); that choice
  is the owner's, and it is open.
- Firefox and Safari ignore `Permissions-Policy`. There, an app page on the shell's origin can use
  a lasting microphone grant the person gave the shell in its own document as well as through a
  popup, and no header changes that. No app page asks for the microphone, and per app origins
  close it.
- So on every browser, Chromium included, a lasting microphone grant to the served origin can
  reach code an agent wrote. What the served interface asks of the person before the first
  recording, given that, is decided in the second part of this record, before any served page asks
  for the microphone.
- Under a path prefix (SD-15), the origin belongs to the proxy and is shared with every other page
  it serves, such as other people's notebooks. These headers govern only what this daemon
  answers; the rest of that origin is outside them, which is why the served interface warns
  before the first recording there.
- An app cannot use the microphone, the camera or screen capture in its own page in a browser that
  enforces the header. The desktop preview already refuses every permission to an app. An app
  that wants speech gets text the person dictated somewhere else and pasted or inserted.
- The header also goes on the non-HTML files under `dist/` and `assets/`. A browser ignores it
  there; sending it on every file keeps the rule one line.

**Browser dictation ruling (PR-21).** The served browser captures audio on the viewer's device
and sends it to the daemon on the host running `serve`. A stream needs the daemon secret. A
user-action proof is not required; on the desktop it decides whether private dictionary terms
may bias recognition. In a served browser, `X-Caller-Provider` states the host's configured
provider and gives private standing when that provider is private. The browser cookie's operator
standing under SD-10 can list private dictionary rows even when that header is absent. Listing
does not create private bias standing or grant a private row an institutional stamp.

A keyless daemon accepts an install of a compiled, pinned speech model with its secret. The
operator can stop browser installs with `biorouter serve --no-dictation-install`,
`BIOROUTER_DICTATION_BROWSER_INSTALL=false`, or managed policy. The first switch passes `false`
only to the daemon started by that `serve` command. A browser may add, edit, accept and delete
dictionary terms one at a time. Publicize and privatize, raising `agent_writes`, and turning chat
learning or dictionary suggestions on stay with the host. The page disables those actions with
the matching host command before a click. A private add also needs private standing.

Before the first microphone recording, the served page shows MSG-SHARED-ORIGIN once per browser
origin. It tells the person that a microphone grant reaches every page on that origin and
recommends **Allow this time** unless every page there is trusted. The person continues from a
fresh click, which keeps `getUserMedia` inside a user gesture. Settings' microphone test follows
the same gate. Behind a JupyterHub path prefix, other notebook pages can share that origin.

The notice is a disclosure, not an authority proof. Chromium's app-page header does not govern a
same-origin popup, and Firefox and Safari do not enforce the header. A keyless daemon's secret
also lets any holder, including an agent shell that recovers it, install a pinned model and make
the browser's permitted dictionary writes. Biorouter Copilot with a per-task grant can click the
served microphone and then Send; this work adds no separate Copilot refusal (DD-88, O-15). ACP
clients that extract text from a chat can carry dictated text outside the served page under their
existing access. Per-app origins and a narrower ACP data boundary are separate future work.

---

## SD-18: The person in the served page sets up providers, and an agent still cannot

**Ruling (owner, 2026-11-14). Supersedes SD-1 in part.** A person who opens the page
`biorouter serve` printed can choose, add and edit the host's model providers and its default
model from that page, with the same Local, Institutional and Public catalog the desktop shows on
first run and in Settings. When no provider is configured, the first page is that catalog
instead of an instruction to run `biorouter configure`, and once a provider is chosen the page
continues into the app without a reload. A caller holding only the daemon secret is refused
exactly as SD-1 refused it, and an open chat still keeps the model it started on.

**Who is the person.** On a daemon that holds no user-action key and whose launcher never meant
to hand it one, a request is the person in the served page (`auth::provider_choice_proof`) when
it carries all of:

1. the served document's session cookie, which only the token exchange sets and which is
   `HttpOnly`, so page script cannot read it;
2. the Fetch Metadata a browser attaches to a script request from a page on the same origin:
   `Sec-Fetch-Site: same-origin`, `Sec-Fetch-Mode: cors` (or `same-origin`) and
   `Sec-Fetch-Dest: empty`. Script cannot set a `Sec-` header, and a browser sends them only to a
   loopback or `https` address, so they also prove SD-15's secure context;
3. the daemon secret, which every API route already requires. The shell that carries it is served
   only to a top-level navigation and cannot be framed (SD-14), so an app page on the same origin,
   which does carry the cookie, cannot obtain it.

**What it admits, and nothing more.** `/config/upsert` and `/config/remove` for the capability
keys (`CAPABILITY_CONFIG_KEYS`) and the destination keys (SD-1's 2026-09-28 addendum),
`/config/set_provider`, `/config/check_provider` (a live check now uses the key just saved), the
custom-provider routes, and `POST /privacy/disclosure/ack`. The page asks
`GET /config/provider_setup` first, which answers the same predicate for its own request and,
when the answer is no, gives one sentence saying why. Every other control that needs a person
(approvals, declassify, reset, the privacy master switch, usage limits, steering) still asks the
desktop's proof, so SD-8 and SD-11 stand as they were. SD-19 (updating `serve`), SD-20 (the
dictation history), SD-21 (skill updates), SD-22 (model checks) and SD-23 (a window's settings
report) describe the other uses of this proof. SD-24 identifies the page as the source of a
single automatic repair request.

**What follows the person's choice.**

- *SD-12's launch pin.* After a write this proof admitted, the pinned value of each capability
  key the route wrote becomes the value it wrote (`launch::adopt_person_choice`), so a new chat
  on the person's choice is not refused as drift. The pin takes the value the route wrote, never
  a fresh read of `config.yaml`, so a shell that edits the file afterwards, or between the write
  and the adoption, is still drift and still refused. A write the proof did not admit (the
  privacy master switch off) adopts nothing.
- *SD-10's standing.* The served page's tier on listings and knowledge bases follows the tier of
  the provider the person chose (`auth::adopt_served_operator_capability`), as it would have had
  the operator chosen it at the terminal before launch.
- *Gate A and the ratchet are untouched.* A chat binds the default when it is created, and a chat
  that has become private stays private. Changing the default from a private model to a public one
  changes what new chats start on, and, because the page states the host's default as its
  capability (SD-12), it also hides private chats from the page until a private default is chosen
  again.

**An open chat keeps its model.** `/agent/update_provider` does not read this proof. The page's
reach follows the host's default, so a chat moved to a model of another tier would drift out of
the page's reach. In the browser the model menu changes the default for new chats, and says that
an open chat keeps its model.

**Keys typed in the page** go to the same secret store the desktop uses (the plaintext
`secrets.yaml` fallback on a headless Linux host), are never logged or echoed (`/config/read`
answers a fixed mask), and are accepted only over a secure context, because the proof itself
needs the browser's Fetch Metadata. A page opened at a plain-HTTP network address is told why it
cannot set up a provider there.

**Why.** SD-1 withheld the choice because nothing could tell the person from a model holding the
secret, and the owner asked on 2026-11-14 that a server be usable from the browser alone, private
or public, any provider. The served page is the one caller on such a daemon that a model reaches
only by deliberately forging a browser. That case was ruled out of scope by the owner on
2026-09-29: an agent on the user's own computer forging a human act is "on them", and the design
should stay simple. What this record closes is every ordinary way a model reaches the daemon: the
secret alone, its HTTP tools, and an app page it wrote.

**Displaced alternatives.**

- *Keep SD-1 and improve the instructions.* Rejected by the owner: a server without a terminal
  session (JupyterHub, a container) had no way to start.
- *Admit the cookie alone.* Rejected: `biorouter serve` hands the daemon its browser token in the
  environment (SD-10), so a model with a shell reads the cookie's value with `ps eww`, and `curl`
  sends it. The Fetch Metadata requirement is what makes that a deliberate forgery rather than an
  ordinary request.
- *Admit the person everywhere the desktop's proof is asked.* Rejected: an approval, a
  declassification or a reset is irreversible or widens a model's reach, and SD-8's reasons for
  withholding them do not change because a provider can now be chosen.
- *Let the page move an open chat to another model.* Deferred, not refused. It needs the page's
  reach to follow each chat's own model rather than the host's default, which is SD-10's open
  decision about the transcript gate.

**Consequences to accept.**

- A model with a shell that sets out to forge a browser request (read the token and the secret
  from the daemon's environment, then send the cookie and the `Sec-Fetch-*` headers with `curl`)
  can choose the host's provider. That is the same deliberate-forgery residual the owner accepted
  for the desktop's key file, and it is no wider than the model's shell, which can already write
  `config.yaml` and wait for the next launch.
- A `--no-token` daemon cannot tell its page from any other local caller, so it keeps SD-1: the
  page says to run `biorouter configure` on the host.
- Every browser that opens the printed address is the person (SD-9 and SD-10 say the same of the
  listings): a colleague given the address can change the host's provider.

Implemented in `crates/biorouter-server/src/auth.rs` (`provider_choice_proof`,
`served_person_present`, `adopt_served_operator_capability`), `launch.rs`
(`adopt_person_choice`), and `routes/config_management.rs` (`get_provider_setup_access` and the
gates). Pinned by `crates/biorouter-server/tests/provider_setup_no_user_key.rs`, its own binary
because the digest and the served operator are process-global `OnceLock`s.

Since PR 3 of the models tab (2026-12), `/config/set_provider`'s write is its own function,
`write_default_provider` in `routes/config_management.rs`. It checks the provider can be built
and writes `BIOROUTER_PROVIDER` and `BIOROUTER_MODEL` together, and it adopts nothing: the route
calls `adopt_person_provider_choice` after it, as before. A census in
`crates/biorouter/tests/privacy_guard_wiring.rs`, `only_the_provider_routes_adopt`, holds
`adopt_person_provider_choice` to its three callers (upsert, remove and set_provider), and
`launch::adopt_person_choice` and `auth::adopt_served_operator_capability` to that one function,
so a new caller that moves SD-12's pin or SD-10's standing turns the build red.

---

## SD-19: The person on the page updates `serve`, and it comes back on the same address

**Ruling (owner, 2026-11-14).** A person using a `biorouter serve` page updates Biorouter from the
page: the lower-left "Update to …" row (or Settings › About › Version) opens one dialog, one click
installs the update, and Biorouter restarts and reloads the page on the new version. Usability
first, with every boundary below holding.

- **Who may install.** Only the person in the served page, by the proof SD-18 set up for
  providers (`auth::served_person_present`: the served document's cookie, and Fetch Metadata
  saying that page's own script sent the request), on top of the secret `check_token` already
  demands. A caller holding only `X-Secret-Key` gets 403 `not_from_the_page`. A `--no-token`
  daemon has no such cookie; there the Fetch Metadata alone stands in, which is no more open than
  everything else on a daemon that chose no token. Reading the status (`GET /headless/update`)
  needs only the secret: it changes nothing.
- **Only a daemon `serve` can restart offers it.** `serve` declares it in
  `BIOROUTER_SERVE_SUPERVISOR=restart-v1` (Unix only, beside `--exit-with-parent`). The desktop
  app's daemon, a hand-started one, a Windows `serve` and a `serve` from before this record never
  set it, so they never install anything and never exit asking to be restarted.
- **Where releases come from.** GitHub's release API for `BaranziniLab/biorouter`, or the feed
  `BIOROUTER_SERVE_UPDATE_FEED_URL` names (a mirror, or a test's local feed) in the same shape.
  Either must be `https`, or `http` to this machine, and so must every file it names. A file is
  installed only when its size and SHA-256 match the `digest` the release publishes; a file with no
  published digest is never downloaded. The asset names are the release's own (CLAUDE.md, "Release
  assets"); this record adds and renames none, so the usage dashboard's classifier is unaffected.
- **How each installation updates.** Decided from where the daemon's own executable lives:

  | Installation | One click when | Otherwise |
  |---|---|---|
  | Linux package (`biorouter-cli`, or the desktop `biorouter`; deb or rpm) | `serve` runs as root, or `sudo -n` works without a password: the package manager installs the release's package | One line for an administrator (below), then one click to restart |
  | macOS app bundle | This account can write the bundle and its folder: the signed `Biorouter-darwin-<arch>-<v>.zip` is unpacked beside it and swapped in | "Install the new version from the download page" |
  | Built from source | Never | "Update it with git pull and a new build" |
  | Windows, or anything unrecognised | Never | "Install the update with the Biorouter app" |

  A package is always updated through its package manager, never by replacing its files, so the
  package database never names a version that is not on disk. A bundle must pass
  `codesign --verify --deep --strict`, and when the installed bundle names a team, the new one must
  name the same team (Squirrel.Mac's rule for the desktop app). A bundle is refused while the
  desktop app is open from it.
- **The administrator's line.** It copies the file the daemon already downloaded and verified into
  a file only root can write, checks the SHA-256 of that copy, and installs it:
  `sudo sh -c 'f=$(mktemp --suffix=.deb) && cp "<downloaded file>" "$f" && chmod 644 "$f" && echo "<sha256>  $f" | sha256sum -c --quiet - && apt-get install -y "$f"; …'`.
  The copy is what makes it safe to hand to root: the download sits in this account's folder,
  where an agent's shell could change it after it was verified. Once the new version is on disk
  (from this line, `apt upgrade`, or anything else), the page offers **Restart**.
- **Running as root.** When `serve` runs as root (common in a container) the package manager runs
  directly. That grants nothing new: an agent in that daemon already has a root shell. The same
  holds for passwordless `sudo`.
- **Keeping the way back.** A package update first downloads and verifies the running version's
  own package from the same feed; without it the update is refused, because there would be no way
  back. A bundle update keeps the replaced bundle beside the new one (`.<name>.previous`). Before
  anything restarts, the new binaries must run and print the new version; a package whose binaries
  do not (the wrong CPU, too old a C library) is put back at once and the page says so, with
  nothing restarted.
- **The restart.** The daemon writes a restart plan, stops (waiting two seconds for open requests
  rather than ten), and exits with 75. `serve` re-executes itself in place: same pid (a terminal,
  `nohup` or a systemd unit sees nothing end), same command line, same address. When the new
  daemon answers (it gets five minutes, not the usual one, so a first start that migrates its
  stores is not mistaken for a failure; a daemon that exits is caught at once), the update is kept
  and the kept copy deleted. When it does not, or anything else in the new image's start fails
  first (a moved web folder, the port), `serve` puts the previous version back and re-executes
  that, and the page says "Biorouter X didn't start, so Y was put back." An administrator's install
  has no way back here: `serve` starts whatever is on disk, and says so in the terminal if that
  fails.
- **Running chats.** The install answers 409 `turns_running` while a turn runs, unless the request
  says `stopRunning: true`. The dialog shows "N chats are still working and will stop." before the
  click, so the click itself is that consent.
- **The page.** "Downloading update…" with progress, then "Update ready to install" with one
  button, then "Updating…" and "Restarting…", then a reload into the new version. Every open page
  reloads by itself once Biorouter is back, including one that never saw the update start: the
  first status request the new daemon refuses (401, or 429 from its failed-secret throttle) is the
  signal. A page that reloaded moments ago and is still refused says the address changed instead of
  reloading again.
- **A look at the feed that fails** (an outage, a rate limit) never takes away an update already
  downloaded and verified; it stays one click away.

**The token across the restart.** The same token keeps working, which extends SD-9 rather than
changing it. SD-9 makes stopping `serve` the operator's revocation; an update the person on the
page asked for is not a stop, and `serve` keeps running under the same pid. A token the operator
chose (`--token`, `BIOROUTER_BROWSER_TOKEN`) is found again where it came from; one this launch
minted is carried to the re-executed image in a resume record readable by this account alone and
deleted the moment it is read. The daemon secret is not carried: the new daemon mints its own, and
the page learns it by reloading with its access cookie. That is also how the page knows the new
daemon is up: its status request with the old secret first fails (nothing listening), then answers
401 (a daemon that does not know it).

**Why.** A `serve` installation usually runs on a server nobody sits at, so the desktop app's
updater never reaches it, and "upgrade the installed packages on the serving machine" (the guidance
until this record) left most users on old versions. One click from the page they already use is
the update path they will actually take.

**Displaced alternatives.**

- *Let any holder of the secret install.* Rejected: a chat's model holds `developer__shell` and
  recovers the secret with `ps eww`, and an agent must not be able to restart the server out from
  under everyone using it.
- *Replace a package's files directly.* Rejected: the package database would name a version that
  is not on disk.
- *Download with `curl` in the administrator's line.* Rejected: it needs `curl` on the server and a
  second download, and the copy-then-check line verifies the same digest without either.
- *Restart only the daemon, leaving the old `serve` running.* Rejected: `serve` decides how its
  daemon starts, and an update that changed that must take effect now.
- *A new token after an update.* Rejected: every open page, bookmark and colleague would need the
  new address, which is the hiccup this record exists to remove.

**Consequences to accept.**

- Like SD-18's proof, the cookie is not a proof of a person against something that reads the
  daemon's environment, where `serve` puts the token beside the secret. An agent that does that
  can install an update the page would have offered. It cannot install anything else: only a file
  matching the release's published digest is ever installed. The owner's ruling of 2026-09-29
  (a local agent forging a person's action is not a threat this product designs against) applies.
- Restarting stops every running chat, background shell job and scheduled run on that daemon.
- Updating a Linux package needs network access to the feed twice (the update and the running
  version's own package) and the disk for both.
- A Linux arm64 server is offered no update: no arm64 package is published, so the page shows no
  update row there rather than an error.
- A rollback after the new version has migrated a store (the chat database) puts back a version
  that may not open that store. The five-minute first-start window makes that unlikely; it is not
  ruled out.

---

## SD-20: The person in the served page has the dictation history, and an agent still does not

**Proposed (2026-11-26), awaiting the owner's ratification**, with the dictation history it serves
(DD-96 in the [dictation implementation plan](../history/local-dictation-2026-11/implementation-plan.md#decisions-of-the-2026-11-26-campaign)).
The [dictation history](../dictation/history.md) keeps the text of every dictation a person
started, private unless they choose otherwise, and its private entries are the person's alone
(P-17). SD-18 says the served person is admitted on no other route without a new record, so this is
that record for the history. On a daemon that holds no user action key and whose launcher never
meant to hand it one, the person in the served page (`auth::served_person_present`, the same two
signals SD-18 and SD-19 read: the served document's `HttpOnly` cookie, and Fetch Metadata saying
that page's own script sent the request) is the person whose history it is, exactly as a request
with the user action proof is on the desktop's daemon.

**What it admits, and nothing more.**

- *Recording.* A stream the served person sends is kept in the history
  (`HttpCaller::records_dictation_history`). A stream from anyone else holding the secret gets its
  transcript and leaves no entry.
- *Listing.* The served person is listed private entries (`lists_dictation_history_entry`). Anyone
  else holding the secret is listed public entries only, with no count of the rest, and the page
  says MSG-HISTORY-PRIVATE-ELSEWHERE.
- *Writes* (`authorizes_dictation_history_write`). The served person may change an entry's tier and
  raise a setting. Anyone else may delete and clear the entries it can list and lower a setting,
  and is refused a tier change with MSG-HISTORY-HOST-TIER and a raise with
  MSG-HISTORY-HOST-SETTINGS, which name the `biorouter dictation history` command to run on the
  server. Each refusal is decided from the request before an id is read.

The served person is a field of `HttpCaller` that only these three methods read. `session_reach`,
the transcript gate, never reads it (`the_transcript_gate_does_not_read_the_served_person` in
`routes/session_reach.rs`), for the reason SD-10 gave the served operator's tier: admitting the
served person there would hand a browser private chats it has always been refused. A stated private
`X-Caller-Provider` and the served operator's tier never list a private dictation on any daemon while
the privacy tiers are on:
such a caller is a model or a host, and no model reads the history over HTTP. A model reads it only
through the `dictionary__search_dictations` tool, in the person's own chat, under the privacy tiers.

**Why.** Without this record a `serve` host's browser would see no private history at all, and
since every new dictation is private by default, it would see no history: the page would record the
person's text and never show it back to them.

**Displaced alternatives.**

- *Admit every holder of the secret on a keyless daemon.* Rejected: a chat's model holds
  `developer__shell` and recovers the secret with `ps eww`, and the history is the record of the
  person's speech from every surface, not one chat's data.
- *Admit a stated private capability, as the dictionary's listing does.* Rejected for the history
  alone: that caller is a model.
- *Keep the history off on `serve`.* Rejected: the person on a server is the one most likely to lose
  dictated text, because nothing on the server shows it again.

**Consequences to accept.**

- As for SD-18 and SD-19, the cookie and the Fetch Metadata are not a proof of a person against
  something that reads the daemon's environment, where `serve` puts the token beside the secret. A
  model with a shell that sets out to forge a browser request can read the private history. The
  owner's ruling of 2026-09-29 (a local agent forging a person's action is not a threat this
  product designs against) applies.
- A `--no-token` daemon cannot tell its page from any other local caller, so nobody there is the
  served person: nothing is recorded and no private entry is listed.
- Every browser that opens the printed address is the person (SD-9 and SD-10): a colleague given the
  address reads the host's private dictations.

Implemented in `crates/biorouter-server/src/routes/session_reach.rs` (the `served_person` field and
the three `HttpCaller` methods), `routes/dictation_history.rs` and `routes/dictation.rs` (the
recording). Pinned by `crates/biorouter-server/tests/dictation_history_no_user_key.rs`, its own
binary because the user action digest and the served operator are process-global `OnceLock`s.

---

## SD-21: The person in the served page acts on skill updates, and an agent still cannot

**Decided (2026-12-05)**, with [automatic updates for BAAM skills](../extensions/skill-updates.md)
(decision 10 of that design: no global switch, a per-skill stop, and this record for `serve`). A
`serve` daemon runs the same update schedule as the desktop's, so a shared lab host keeps its BAAM
skills current with nobody signed in: clean updates apply by themselves, and nothing here changes
that. What needs a person is everything that overwrites or pins a person's own content.

**What it admits, and nothing more.** On a daemon that holds no user action key and whose launcher
never meant to hand it one, the person in the served page (`auth::served_person_present`, the
served document's `HttpOnly` cookie and Fetch Metadata saying that page's own script sent the
request, the signals SD-18 to SD-20 read) may:

- apply a waiting update, including over a copy they changed, and switch an edited superseded skill
  to its replacement (`POST /skills/updates/apply`);
- keep their own version, and stop or resume a skill's automatic updates
  (`POST /skills/updates/settings`);
- restore a backup (`POST /skills/updates/restore`);
- delete a skill's saved copies, one or all (`POST /skills/updates/backups/delete`);
- mark a skill notice shown for the `served` surface (`POST /skills/updates/notices/claim`);
- skip the running-chat deferral of a check (`POST /skills/updates/check`).

These routes ask `routes::shell::package_removal_allowed`, the admission removing a package already
makes (`brxt_uninstall`), rather than a new rule: the user action proof on a daemon that holds a
key, the served person on a keyless `serve` daemon, and a same-origin page script on a tokenless
loopback `serve` daemon. A request stating `X-Caller-Provider` is a model, and is refused on every
daemon. Anyone else holding the secret, which is what a chat's model that recovered it from the
environment has, is refused with one sentence that names the Skills page and `biorouter skill
update`. It may still read every state, the history and the notices (`GET /skills/updates`,
`GET /skills/updates/history`, `GET /skills/updates/notices`), and ask for a check, which does only
what the schedule would do on its own.

**Why.** A served host's person would otherwise have no way to answer the one question the engine
asks a person (Update or Keep my version) except a terminal on the server, and the notice for it
would be used up by the first secret holder that asked, so the person would never see it.

**Displaced alternatives.**

- *Admit every holder of the secret on a keyless daemon.* Rejected: an update over an edited copy
  replaces the person's analysis files, and a chat's model holds `developer__shell`.
- *Refuse these routes on `serve` and point at the terminal.* Rejected: the same person installs
  skills from the served page, and would be stuck with an update they cannot apply.
- *A global switch for automatic updates.* Rejected by the design, as extensions have none; the
  per-skill **Stop automatic updates** is the control.

**Consequences to accept.**

- As for SD-18 to SD-20, the cookie and the Fetch Metadata are not a proof of a person against
  something that reads the daemon's environment; the owner's ruling of 2026-09-29 applies.
- Every browser that opens the printed address is the person (SD-9, SD-10): a colleague given the
  address can apply or restore the host's skills, or delete their saved copies.
- The agent's `updateSkills` tool needs an approval carrying proof of a person, which a `serve`
  daemon can never grant, so the roster withholds it there with the other proof-backed skill
  mutations (SD-8); the person in the page uses Settings.

Implemented in `crates/biorouter-server/src/routes/skills.rs` (`a_person_asked`,
`refuse_without_a_person`) and `routes/shell.rs` (`package_removal_allowed`, now `pub(crate)`).
Pinned by `crates/biorouter-server/tests/skill_updates_no_user_key.rs` (the served page's cookie
with same-origin Fetch Metadata is admitted; the secret alone, the cookie alone, a cross-site
request, a wrong cookie and a request naming a provider are refused; the reads need only the
secret), its own binary because the user action digest and the served operator are process-global
`OnceLock`s. The tokenless arm (`--no-token`) is pinned by
`routes::skills::tests::a_tokenless_serve_page_is_admitted_and_an_agent_naming_its_provider_is_not`,
which runs in a process of its own.

---

## SD-22: The person in the served page checks the host's public models, and private ones only with private standing

**Proposed (2026-12-05), awaiting the owner's ratification**, with the Models page it serves
([model setup](../providers/model-setup.md)). A model check sends a saved key to its provider with
a short request, so `POST /models/checks` asks the proof a live `/config/check_provider` asks.
SD-18 says the served person is admitted on no other route without a new record, so this is that
record for the checks.

**What it admits, and nothing more.**

- *Public targets on proof alone.* On a daemon that holds no user action key and whose launcher
  never meant to hand it one, the person in the served page (`auth::provider_choice_proof`: the
  served document's `HttpOnly` cookie and Fetch Metadata saying the page's own script sent the
  request, as in SD-18) may start a check of a public model (`POST /models/checks`), read it
  (`GET /models/checks/{id}`, which any holder of the secret may read) and stop it
  (`POST /models/checks/{id}/cancel`).
- *Private targets only with private standing.* A private target also needs the caller's private
  standing (`HttpCaller::model_details_standing`), which on a keyless daemon is SD-10's operator
  tier: the person at a page whose configured model is Private may check private models, and the
  person at a page whose model is Public may not. The refusal names where the check can run: "Check
  it from the Biorouter app, or run `biorouter models check <id>` on the server." Check all leaves
  those rows out and says so, rather than refusing the whole request.
- *Details follow the same standing.* `GET /models/status` and `GET /models/checks/{id}` show a
  private row's address, model, step sentences and fix line only to a caller with private standing,
  and reduce them for anyone else (`model_setup::reduce_for`, `reduce_job`). No response carries a
  key's value.

So SD-22 grants nothing SD-10 does not already grant for listings. A caller holding only the daemon
secret starts and stops nothing, reads private details reduced, and does not see a job the page
started in `GET /active_work`: such a job names no chat, and work that names no chat is answered as
a private chat's.

**Why.** Without it, the Models page on a `serve` host would show every row as Not checked and give
the person who set up the providers there no way to learn whether they work, short of starting a
chat on each one.

**Displaced alternatives.**

- *Admit the served person to every check.* Rejected: a page whose host model is Public would then
  send a private provider's key on a click from a page that may not even list that provider's chats.
- *Refuse every check on `serve`.* Rejected: the person who chose the providers in the page (SD-18)
  could not see whether the key they typed works.
- *Let any holder of the secret start a check.* Rejected: a chat's model holds `developer__shell` and
  recovers the secret with `ps eww`, and a check spends the person's key.

**Consequences to accept.**

- As for SD-18 to SD-20, the cookie and the Fetch Metadata are not a proof of a person against
  something that reads the daemon's environment; the owner's ruling of 2026-09-29 applies.
- A `--no-token` daemon cannot tell its page from any other local caller, so nobody there starts a
  check from the browser; `biorouter models check` on the server still works.
- Every browser that opens the printed address is the person (SD-9 and SD-10).

Implemented in `crates/biorouter-server/src/routes/models.rs` and
`HttpCaller::model_details_standing` in `routes/session_reach.rs`. Pinned by
`crates/biorouter-server/tests/models_checks_no_user_key.rs`, its own binary because the user
action digest and the served operator are process-global `OnceLock`s.

---

## SD-23: The person in the served page reports its window's settings, and an agent still cannot

**Proposed (2026-12-08), awaiting the owner's ratification**, with the window channel of the
settings a chat can change ([settings reference](../configuration/settings-reference.md)). Some
of those settings live in a window (appearance, text size, the sidebar, the chat list's view) or
in the desktop app's main process (the menu bar and dock icons, keeping the computer awake, spell
check, dictation into other apps), where the daemon cannot write them. The daemon publishes such a
change on the catalog feed with its value and waits; every open window applies it through the
owner's own function and answers on `PUT /settings/client-state` with what it applied (and the
value before), what it skipped and why, and a snapshot of the values it may report, which is what a
chat's read of those settings answers from. SD-18 says the served person is admitted on no other
route without a new record, so this is that record for the report.

**What it admits, and nothing more.**

- *The report.* On a daemon that holds no user action key and whose launcher never meant to hand it
  one, the person in the served page (`auth::served_person_present`: the served document's
  `HttpOnly` cookie and Fetch Metadata saying that page's own script sent the request, the signals
  SD-18 to SD-22 read) may send its window's report, as a request with the user action proof does on
  the desktop's daemon. The route then files the report as a browser page's whatever surface it
  names, so it never speaks for the desktop's main process: a served page's snapshot of a main-owned
  value is dropped, and its answer to a main-owned change counts for nothing.
- *A chat's change, only within the chat's reach.* An answer to a change issued for one chat (the
  chat's reasoning effort) counts only when the caller reaches that chat (`usage_limit::reach_chat`,
  the `session_reach` decision every chat-naming route asks). A page stating a public model cannot
  answer a private chat's change; its answer is dropped, the change ends "No Biorouter window
  answered", nothing is journaled, and the rest of the report still lands.
- *What a report may carry.* A snapshot never names a sensitive value, a setting only the person
  changes, a held setting or one chat's setting; the route refuses such a report (400) before it
  reads a chat. An answer counts only for a change this daemon issued and still waits on, and every
  value is checked against the registry.

A caller holding only the daemon secret, which is what a chat's model that recovered it from the
environment has, is refused (403) and changes nothing: it can neither answer a waiting change, which
would journal a change no window made, nor alter what a read of a window's setting reports. The
change feed holds the other half: a chat-scoped settings change is shown on `GET /catalog/changes`
only to a caller that may list that chat (`HttpCaller::lists_session`), and a withheld change never
answers a poll early.

**Why.** Without this record a `serve` host's page would apply a chat's change to its appearance or
text size and could never say so, so every such change would end "No Biorouter window answered",
and a chat's read of those settings would find no window open.

**Displaced alternatives.**

- *Admit every holder of the secret on a keyless daemon.* Rejected: a chat's model holds
  `developer__shell` and recovers the secret with `ps eww`; it could then answer the chat's own
  change as applied, or report a value the person never chose.
- *Treat a served page as a desktop window.* Rejected: a browser has no main process, so a served
  page that answered a main-owned change would say the desktop's menu bar moved when nothing did.
- *Leave window settings off on `serve`.* Rejected: appearance, text size and the sidebar are the
  same controls in the served page, and a chat there should change them as it does on the desktop.

**Consequences to accept.**

- As for SD-18 to SD-22, the cookie and the Fetch Metadata are not a proof of a person against
  something that reads the daemon's environment; the owner's ruling of 2026-09-29 applies. Such a
  forger could answer a waiting change as applied, so the journal would record a change no window
  made; it still changes no setting.
- A `--no-token` daemon cannot tell its page from any other local caller, so no page there reports:
  a chat's change to a window setting ends "No Biorouter window answered".
- Every browser that opens the printed address is the person (SD-9 and SD-10): each open page
  answers, and the first that applied a change answers it.

Implemented in `crates/biorouter-server/src/routes/settings.rs` (`put_client_state`,
`report_surface`, `within_reach`), `crates/biorouter/src/settings/window.rs` (`WindowChannel`,
`check_report`) and `routes/catalog.rs` (the change feed's filter). Pinned by
`crates/biorouter-server/tests/settings_client_state_no_user_key.rs`, its own binary because the
user action digest and the served operator are process-global `OnceLock`s, and by
`the_served_person_is_admitted_only_where_a_record_says` in
`crates/biorouter/tests/privacy_guard_wiring.rs`.

---

## SD-24 — Automatic repair of a live preview

**Proposed for owner review.** SD-8 already describes the preview asking for a repair
when a generated figure fails during a live turn or within 15 seconds of one. The browser
can continue to do this in a writable chat. It cannot use the repair path to send arbitrary
hidden instructions. A repair can start a new model turn and incur the usual cost.

The renderer discards the page's error details. The server accepts a hidden request only
when its one text block exactly matches the bundled `artifact-repair.txt`, with the expected
user role, agent-only visibility and no annotations or extra content. A daemon with a user
action key requires the desktop proof. If the launcher expected a key and the daemon never
received one, it refuses the repair. Only a deliberately keyless daemon can accept SD-18's
same-origin page proof for that exact request. A tokenless page or a caller with the
daemon secret alone cannot send it.

Page identity gives no authority to approve a tool, steer a child chat, grant a continuation
or change a session's reach. The session, incarnation and child checks run first. A repeated
turn ID can only attach to the existing turn. The daemon checks the source and content of
the repair request. Only the renderer can observe a broken preview and its grace period.

The previous input path trusted the sender to describe the role and visibility of a new
message. Requiring ordinary, visible user text or images for every input would also suppress
the existing repair. Keeping the fixed instruction in the application prevents an embedded
page from choosing what the model sees. Normal tool and approval policies apply to the repair.

See `crates/biorouter-server/src/routes/reply.rs`, `crates/biorouter-server/tests/artifact_repair_reply.rs`,
`crates/biorouter/tests/privacy_guard_wiring.rs` and `ui/desktop/src/types/message.test.ts`.

---

## SD-25: The person in the served page picks the look of a figure, and an agent still cannot

**Proposed for owner review.** A figure offers Larger text, Fewer labels and Other colors. The
page draws the choice at once. `POST /sessions/{session_id}/figures/{figure_id}/look` keeps it with
the chat, so it is there when the chat is opened again, and the model is told in one line that the
person chose it. That line is why the write needs a person: a caller that holds only the daemon
secret could otherwise put words in the person's mouth.

**The ruling.** The route asks `session_reach` for the chat first, and gives its refusal word for
word. Then it needs the user-action proof. On a daemon that holds no key, and whose launcher
promised none, SD-18's proof of the person in the served page is accepted instead. A desktop daemon
whose key did not arrive refuses, as everywhere else.

**What it can do.** The body is a list of the three names and nothing else, for one figure id of a
fixed shape. It changes how a figure of that chat is drawn. It reads nothing back but the list it
stored, answers the same whether or not the chat has such a figure, starts no turn, and moves no
chat in the sidebar. A private chat stays out of reach of a page without private standing.

**What was considered.** Keeping the choice in the browser only, as the page first did: it was lost
on a reload and the model never knew of it, so its next change to the figure undid what the person
had picked. Admitting any caller in reach, as a usage limit does on a keyless daemon: the cost there
is the person's own money, and here it is a false statement about what the person did.

See `crates/biorouter-server/src/routes/figures.rs`, `crates/biorouter-server/tests/figure_looks_route.rs`,
`crates/biorouter/src/agents/figure_looks.rs` and `crates/biorouter/tests/privacy_guard_wiring.rs`.

---

## Related documentation

- [Model setup](../providers/model-setup.md): the Models page and the checks SD-22 serves.
- [Architecture of the serving path](serve-architecture.md) — how the decisions above are built.
- [Browser access](browser-access.md) — the user-facing guide to `biorouter serve`.
- [Privacy tiers](../security/privacy-tiers.md) — the classification system SD-1 protects.
- [Dictation history](../dictation/history.md): the store and the rules SD-20 serves.
- [Automatic updates for BAAM skills](../extensions/skill-updates.md): the routes SD-21 gates.
- [Settings reference](../configuration/settings-reference.md): every setting a chat can read,
  including the window and main settings whose report SD-23 admits.
- [Environment variables](../configuration/environment-variables.md) — the settings the daemon
  and the command read.
