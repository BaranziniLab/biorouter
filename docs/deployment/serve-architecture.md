# How browser-served Biorouter is built

> **What this is.** The architecture of the serving path: what `biorouter serve` starts, how the
> daemon serves the interface, how a browser is authenticated, what the person on the page may
> change (provider setup, updating `serve`, speech-model installs), and which pieces of the old
> reverse-proxying front door were deleted rather than moved.
> **Status:** Current. Describes shipped code; every mechanism below is in the tree and
> exercised by the serve steps of the `integration (ubuntu, 3/3)` job in
> `.github/workflows/rust.yml`.
> **Audience:** developers working on `biorouter-server`, `biorouter-cli`, or the renderer.

Biorouter's interface is a single-page application. The desktop application loads it inside
Electron; browser-served Biorouter loads the same bundle over HTTP. This page describes the
second path — what serves the files, what authenticates the request, and why the arrangement
looks the way it does.

The reasoning behind each choice is recorded separately in [the decision
records](serve-decisions.md); this page assumes them and describes the result. Read
[browser access](browser-access.md) if you only want to use the command.

---

## The shape, in one picture

```text
  biorouter serve
        │
        │  spawns; stdin closed by default (SD-1, SD-7)
        ▼
   biorouterd  ── serves ──▶  the interface bundle at  /
        │                     the interface's own endpoints at  /headless/*
        │                     the agent API at its existing paths
        │
        └── one process, one origin, one secret
```

Everything the browser talks to is the daemon, on one origin. There is no second process and no
proxy hop.

## Why one origin does so much work

The previous arrangement put a separate binary in front of the daemon, serving the bundle itself
and reverse-proxying everything else. Three properties follow from removing that hop, and they
are the main reason the change is worth making.

**WebSockets work at all.** `/ui/workspace` (workspace control) and `/apps/{id}/agent` (an
application's live agent socket) are daemon routes. Reached on the daemon's own origin
they need nothing added. Through the old proxy they could not work, and the client's
retry-with-backoff meant they failed silently rather than reporting it.

**There is one secret, checked once.** The proxy held the daemon's credential and attached it to
whatever arrived. Now the browser presents the same credential every other client presents, and
`check_token` is the only thing that inspects it.

**The interface's own endpoints are authenticated.** The sixteen `/headless/*` paths — the
filesystem browser, settings, extension installation, skill extraction — were previously served
by a router carrying exactly one layer, `TraceLayer`. Moved into the daemon they sit behind the
same middleware as everything else.

## What the daemon does with a web directory

`Settings` gains a third field beside `host` and `port`. It is a flat structure read from the
environment with a `BIOROUTER_` prefix, so the new setting is `BIOROUTER_SERVE_UI`, pointing at
a directory containing the built bundle. When it is unset the daemon behaves exactly as it does
today and serves no interface — which is what the desktop application wants, since Electron
loads the bundle itself.

When it is set, the daemon mounts two things:

| What | Path | Authentication |
|---|---|---|
| The application shell | `GET /` | Browser token, exchanged for a session cookie |
| Hashed static assets | `/assets/*` and other built files | None — they carry no secrets |
| The interface's own endpoints | `/headless/*` | The ordinary secret-key header |

The bundle is relative and the shell names its mount in a `<base href>`, so it works at the root
of a hostname and under a path prefix a reverse proxy removes, and nothing rewrites it
([SD-15](serve-decisions.md#sd-15-behind-a-reverse-proxy-at-the-root-or-under-a-path), which
supersedes SD-4; see [Where the bundle comes from](#where-the-bundle-comes-from)).

### The interface's routes never reach the daemon

The application uses a **hash router** (`ui/desktop/src/App.tsx`, `ImmediateHashRouter`).
Every one of its routes — `settings`, `sessions`, `knowledge`, `apps` and the rest — lives in
the URL fragment, and a fragment is never sent to a server. Whatever the user navigates to, the
daemon sees a request for `/`.

Two consequences worth knowing before changing anything here:

- **The application's route space and the API's URL space cannot collide.** They would
  otherwise: `/sessions/{session_id}` is a real API route, and a browser-history router asking
  for that path would be answered by the API rather than by the shell — a `401` on what looks
  like an ordinary page load.
- **The catch-all fallback is defensive, not load-bearing.** It exists so an unexpected path
  returns the application instead of a bare `404`, and it is gated exactly as `/` is so it
  cannot become a way to read the shell without the token.

> **Warning.** Switching the interface to a browser-history router would make the collision
> above real, and it would surface as a handful of pages that 401 while the rest work. If that
> change is ever made, the API needs a path prefix of its own first.

### The two things injected into the shell

The renderer already knows how to run outside Electron. `ui/desktop/src/renderer.tsx` reads a
global the server places in the document:

```ts
const globalConfig = window.__BIOROUTER_HEADLESS_CONFIG__ ?? {};
```

and takes its secret from it, falling back to query parameters and `sessionStorage`. Its API base
and interface endpoint base come from the other injection, the `<base href>` that names where the
interface is mounted (`new URL('./', document.baseURI)`), because the daemon does not know the
address the browser used and a proxy may have removed a path prefix from it. The daemon's only job
is to write those two things into the document before handing it over. Everything downstream — the ninety-six-method shim that stands in for
`window.electron`, the API client, the secret handling — already exists and is unchanged.

> **Why this matters for scope.** There is no second frontend and there never was. One Vite
> bundle serves both Electron and the browser, and the shipped Electron bundle already contains
> the browser shim. Interface features reach the browser automatically unless they depend on an
> Electron main-process capability.

## Authenticating a browser

A browser's first request cannot carry a header, so the secret-key scheme every other client uses
cannot gate the initial document. The exchange is therefore:

1. `biorouter serve` mints a random browser token for the launch (or takes the operator's from
   `--token` or `BIOROUTER_BROWSER_TOKEN`) and hands it to the daemon. The banner prints the URL
   with the token only to a terminal, for a minted token, or with `--print-url`; elsewhere it
   prints the URL without the token, and `biorouter serve url` reads the whole address from a file
   only that account can read (`commands::serve::save_address`; issue #524, recorded under
   [SD-9](serve-decisions.md#sd-9--the-launch-token-works-until-the-daemon-stops-it-is-not-single-use)).
2. `GET /?t=<token>` validates it, sets an `httpOnly`, `SameSite=Strict` session cookie, and
   answers a short page of the daemon's own origin that moves the browser on to the interface's
   mount (`./`, so it stays under a proxy's path prefix). It is a page
   and not a redirect because a redirect keeps a `SameSite=Strict` cookie off a navigation another
   site started, and `serve --open` starts one from a `file:` page (below). The cookie is also
   `Secure` when the browser reached the address over `https` (`auth::browser_used_https`), and
   never on plain `http` to loopback, where the browser would then never send it back.
3. `GET /` with that cookie returns the shell, with the daemon's secret injected into it. Any
   `biorouter_session` cookie the request carries counts, not only the first: a browser keeps one
   per `Path`, sends the longest path first, and an earlier launch with a longer `--public-url`
   path leaves one behind.
4. From then on the application presents `X-Secret-Key` exactly as the desktop renderer does.

**A valid link opened at the wrong address.** With `--public-url` naming a path, the session
cookie is scoped to that path, and a browser that redeems the token anywhere else never sends it
back. The proxy strips the path, so the daemon cannot see where the browser is. The exchange
therefore also sets `biorouter_exchanged`, a marker with no `Path` (the browser scopes it to the
address it is really on), a value random per daemon run and nothing of the token. When the marker
comes back without a session cookie, the refusal names the declared address
("This is not the address Biorouter was started with") instead of asking for the token.

**How `--open` hands the address to a browser.** The address carries the token, which works until
the daemon stops, and whoever redeems it gets the shell and the daemon's secret with it. A browser
opener's arguments can be read by every account on the machine (`ps` on macOS, and
`/proc/<pid>/cmdline` on Linux for as long as a browser started that way runs), so `serve` never
hands the address to one. It writes the address into a page only the operator's account can read
(mode 0600, in a 0700 folder in Biorouter's state directory) and hands the opener that page's path.
The page sends the browser on with a meta refresh, and `serve` removes it two minutes later, or
when it stops. `biorouter apps open` hands over an app's launch link the same way.

The cookie gates **the document only**. It is deliberately not accepted as authentication on the
API routes: doing so would make every API route reachable by a cookie the browser attaches
automatically, which is a cross-site request forgery surface that the header scheme does not
have. Keeping the cookie's job to one request means `check_token` is unchanged.

The cookie has one other reader, and it narrows rather than admits. An API request that has
already passed `check_token` and also carries the cookie came from the document this daemon
served, so the listing and knowledge-base gates give it the tier of the provider the operator
configured. A request holding only the secret is a public caller there. The transcript gate never
reads the cookie. See
[decision SD-10](serve-decisions.md#sd-10--the-served-interface-keeps-its-operators-reach-on-listings-and-knowledge-bases-and-gains-nothing-else).

> **Warning.** `check_token` records a failed attempt for every request without the secret and
> refuses after twenty inside sixty seconds, keyed on the peer address. The browser-token check
> must not feed that same counter — a mistyped URL would otherwise lock the user out of their own
> machine for a minute, and behind network address translation it would lock out their
> colleagues too.

## What the person on the page can change

A `serve` daemon holds no user-action key, so it cannot ask for the desktop's proof of a person.
Three things are still open to the person in the served page, and to nobody else. Everything else
that needs a person (approvals, declassify, reset, steering) still asks the desktop's proof, so SD-8
and SD-11 stand.

**Providers and the default model ([SD-18](serve-decisions.md#sd-18-the-person-in-the-served-page-sets-up-providers-and-an-agent-still-cannot)).**
`auth::provider_choice_proof` counts a request as the person when it carries all three of:

1. the served document's session cookie, which only the token exchange sets;
2. the Fetch Metadata a browser attaches to the page's own script requests: `Sec-Fetch-Site:
   same-origin`, `Sec-Fetch-Mode: cors` (or `same-origin`) and `Sec-Fetch-Dest: empty`
   (`auth::sent_by_same_origin_page_script`);
3. the daemon secret, which every API route already requires.

A caller with only the secret is refused. The proof admits `/config/upsert` and `/config/remove`
for the capability and destination keys, `/config/set_provider`, `/config/check_provider`, the
custom-provider routes and `POST /privacy/disclosure/ack`. The page asks `GET /config/provider_setup`
first, which answers the same predicate for its own request and says why when the answer is no.
`/agent/update_provider` does not read this proof, so an open chat keeps its model. Because a
browser sends Fetch Metadata only to an `https` or loopback address, a key typed in the page never
crosses a network unencrypted, and a `--no-token` daemon, which has no cookie to check, keeps the
old refusal.

**Updating `serve` ([SD-19](serve-decisions.md#sd-19-the-person-on-the-page-updates-serve-and-it-comes-back-on-the-same-address)).**
The update is offered only when `serve` declared `BIOROUTER_SERVE_SUPERVISOR=restart-v1` on the
daemon it started, which it does on Unix only. The desktop app's daemon, a hand-started one and a
Windows `serve` never offer it. Only the person on the page can install, by the same proof
(`auth::served_person_present`); a request with only the secret gets 403 `not_from_the_page`.

- A release file is installed only when its size and SHA-256 match the digest the release
  publishes. Releases come from GitHub, or from `BIOROUTER_SERVE_UPDATE_FEED_URL`, which must be
  `https`, or `http` to this machine.
- How it installs depends on where the daemon's executable lives: the package manager for a deb or
  rpm, a swap of the signed app bundle on macOS, and no one-click install for a source build or on
  Windows.
- The daemon then exits with status 75 and `serve` re-executes itself with the same pid, command
  line and address (`commands/serve_restart.rs`). A token this launch minted is carried across in a
  resume record readable only by this account; the new daemon mints its own secret.
- If the new version does not start, `serve` puts the previous version back and re-executes that.

The code is in `crates/biorouter/src/serve_update/` (feed, install, records, updater), the routes
in `crates/biorouter-server/src/routes/serve_update.rs`, and the supervisor in
`crates/biorouter-cli/src/commands/serve.rs` and `serve_restart.rs`.

**Speech models.** The browser records and the host transcribes. The operator can stop browsers
from installing speech models with `biorouter serve --no-dictation-install`,
`BIOROUTER_DICTATION_BROWSER_INSTALL=false` or managed policy; a keyless daemon then refuses a
browser install with "Dictation is not set up on this server." and the host still installs with
`biorouter dictation install`. The ruling is the browser dictation ruling in
[SD-17](serve-decisions.md#sd-17-app-pages-turn-the-microphone-off-the-grant-still-belongs-to-the-origin).

## Reaching it from another machine

The default bind is loopback (SD-2). A non-loopback bind is requested explicitly and requires a
token, and in that configuration the command prints a URL built from a reachable address rather
than `127.0.0.1`, so it can be pasted into a browser on another machine.

Two existing checks constrain what that address may be, and both must be widened deliberately
rather than relaxed:

- `is_local_origin` (`crates/biorouter-server/src/routes/mod.rs`) accepts only
  `http://localhost` and `http://127.0.0.1` on any port. It backs the daemon's cross-origin
  policy, and nothing else.
- The WebSocket routes carry their own origin checks, for cross-site WebSocket hijacking.

Same-origin requests are unaffected by the first — a browser does not apply cross-origin rules
to a page talking to its own origin — but the WebSocket origin gates are explicit checks in
handler code, so both were taught the daemon's own serving origin.

The rule is `origin_matches_host`: the request's `Origin` must match its own `Host` in scheme,
host and port. That is a same-origin test rather than a widening — the browser sets both headers
and neither is reachable from script, so a page on any other origin cannot make them agree. It
needs no configuration and no wildcard, and it holds for every address the interface is reached
at, including ones the daemon could not have enumerated because it bound `0.0.0.0`. Both are
compared whole, so a `Host` of `evil.com.attacker.net` does not admit an `Origin` of
`http://evil.com`, and case is normalised once (`WebOrigin`), as RFC 6454 compares origins.

The scheme is the one the client used to reach the daemon. The daemon speaks plain HTTP, so it is
`http` unless a reverse proxy in front says `X-Forwarded-Proto: https` — the documented way to
put TLS in front of `serve`.

That header is taken on trust, and the reason is a property of the **client** rather than of the
daemon, which is worth stating because the rate-limit key and the CORS predicate both refuse to
trust `X-Forwarded-For`. They are not the same question: `X-Forwarded-For` is the only evidence of
who a caller is, so forging it buys an attacker someone else's identity, while this header only
decides how an `Origin` is compared to a `Host` — and that comparison exists solely to constrain a
**browser** page on another origin, which cannot set this header on a WebSocket handshake at all. A
client that can set it is not a browser and gains nothing by it: it may send no `Origin`, which both
gates admit because their token is the authority there. A trusted-proxy allowlist would add
configuration and close nothing. If the origin test ever becomes load-bearing for callers that are
not browsers, that reasoning has to be revisited with it.

When the header arrives with **several** comma-separated values — a proxy that appends rather than
replaces — the daemon reads the **last**, the one written by the proxy nearest to it. Reading the
first would take whatever the client sent: less trustworthy, since a client-written `https` would
then survive a proxy that appends its own `http`, and less *available*, since a client-written
`http` in front of a legitimate `https` page resolves to `http` and refuses every WebSocket upgrade
from that deployment. Nearly every proxy replaces the header, where the two readings are the same
value, so this matters only for a chain — and a chain whose outer hop is https should have its inner
proxies preserve the value they are handed.

Until QA-D F7 (2026-09-11) the gates also admitted `is_local_origin` — any loopback port, any
scheme — so every other local page's socket passed as the daemon's own, and behind a TLS proxy a
plain-`http` page at the same host passed the authority-only comparison. What remains beside the
same-origin test is one **declared** renderer, and a `serve` daemon declares none. The desktop
app's dev renderer is vite's page on its own port, so the Electron main process names that origin
in `BIOROUTER_RENDERER_ORIGIN` when it spawns the daemon; packaged, it loads from a `file:` URL,
whose WebSocket `Origin` is the literal `file://`, and it declares that instead. Anything else in
that variable is refused with a warning.

`file://` is matched by name, because it has no host and no port for a same-origin test to
compare — which is why it has to be declared to be admitted at all. It was not: the workspace gate
took that literal on every daemon, so a local `.html` opened in Chromium presents exactly that
origin and cleared the gate on a `serve` host, leaving the `?secret=` query token as the whole
authority on a path that is also exempt from `check_token`. `serve` now strips the variable from
the daemon it spawns, so the allowance cannot be inherited from whoever's shell it ran in. The
per-app agent socket has no such allowance and needs none — an app's page is served by this
daemon over http, so it is same-origin with its own socket.

## How `serve` starts and stops the daemon

`biorouter serve` spawns `biorouterd agent` rather than running the server itself (SD-7), so it
is a supervisor, and the half of supervision that matters is stopping. The daemon, not `serve`,
holds the port, answers the browser token and serves the shell that carries its secret — so for
as long as it runs, the URL `serve` printed works. The daemon has to stop whenever `serve` does,
and two layers see to that:

| How `serve` ends | What stops the daemon |
|---|---|
| `Ctrl-C`, or `SIGTERM` (`kill <pid>`, `systemctl stop`) | `serve` sends the daemon `SIGTERM`, waits up to ten seconds, then kills it, and reaps it before exiting. A second request skips the wait. |
| The daemon exits, or never becomes ready | The same path, with nothing or less to stop. |
| `serve` is killed outright (`SIGKILL`), or crashes | On Unix the daemon was started with `--exit-with-parent <pid of serve>`. It sees within half a second that its parent has changed and shuts itself down, exiting regardless ten seconds later. |

The listeners for the first row are installed **before** the daemon is spawned. Installing one
replaces the default action, which for `SIGTERM` was to end `serve` on the spot — so a signal
that arrives during the readiness wait is held until it is read, not lost with the daemon still
running.

Three details are deliberate:

- **The ten seconds exist because a graceful shutdown waits for open connections to finish**,
  and a browser tab left open holds some that never do. The daemon applies the same figure to
  itself when it is orphaned, because then nobody is left to escalate. Measured with one
  request in flight — the renderer's catalog long poll, which an open tab always has parked, for
  up to 25 s — `serve` exited at 10.05 s by killing the daemon; with none, in under 0.1 s. A
  daemon killed that way skips its own cleanup, so a llama-server sidecar it started is left for
  the next launch's pidfile reaper (`llamacpp_sidecar::reap_orphans`).
- **The parent check compares `getppid()` with the pid `serve` named, not with 1.** An orphan is
  re-parented to the nearest *subreaper* — `systemd --user` on most Linux desktops, a
  container's init shim — and to pid 1 only when there is none, so `getppid() == 1` would
  never fire there. And the pid is passed in rather than read by the daemon at startup, because
  a `serve` that died before that read would be recorded as the subreaper that inherited it.
- **The flag is opt-in.** The desktop application starts `biorouterd agent` without it, and so
  does anyone running the daemon by hand.

Windows has neither `SIGTERM` nor the parent check. A console `Ctrl-C` reaches every process
attached to the console, so both stop; `biorouter.exe` ended any other way leaves the daemon
running.

Until 2026-09 neither layer existed, although a comment in `serve` said the first did. The
daemon's `Child` had been moved into the task waiting on it, so the `Ctrl-C` handler held no
handle to kill it with; only a terminal's `Ctrl-C`, which signals the whole foreground process
group, ever reached the daemon. `kill <pid of serve>` from anywhere else left it running with the
port, the token and the secret. `crates/biorouter-cli/tests/serve_lifecycle.rs` stops `serve` by
pid with each signal and asserts the daemon is gone and the port is closed.

## What is deleted

The `biorouter-headless` crate goes entirely (SD-6). Of its two thousand lines, the parts with no
successor are:

- the reverse proxy and its two header allowlists;
- `spawn_biorouterd`, the readiness poll, and the child supervision around them;
- the path-prefix rewriting machinery — the HTML shell rewrite, the per-asset JavaScript and
  stylesheet rewrites, and the routes registered to serve the rewritten copies (SD-4);
- the cloud-metadata probes performed on every start.

What moves rather than dies is the `/headless/*` surface — sixteen paths, seventeen handlers,
since `/headless/settings` answers both `GET` and `POST` — which becomes a route module in the
daemon, and the resolution of where the web directory lives.

## Where the bundle comes from

The bundle the daemon serves is built by Vite from `vite.renderer.config.mts` with a relative base
(`npm run build:web`, which passes `--base ./`), and every platform's packaging calls that script.

A relative bundle holds no address of its own. The shell names `./assets/...`, the code split
chunks resolve against `import.meta.url`, and the stylesheets name their fonts relative to
themselves. So the same bundle works at the root of a hostname and under a path prefix that a
reverse proxy removes before forwarding (issue #402).

> **Warning.** A relative bundle resolves its assets against the document's address, and every
> path the daemon does not route falls through to the shell. Opened at `/a/b`, it would ask for
> `/a/assets/...` and receive the shell again. The daemon closes this by writing
> `<base href>` as the first element of the shell's head, naming the mount relative to the path
> the request landed on (`routes::web_ui::mount_href`): `./` at the mount, `../` one directory
> below it. The bundle used to be built with the root base for this reason, which broke every
> path prefix; see [SD-15](serve-decisions.md#sd-15-behind-a-reverse-proxy-at-the-root-or-under-a-path).
> The renderer reads its API address from the same base (`renderer.tsx`), so nothing in the
> served page assumes it is at `/`.

A directory named explicitly — `--web-dir`, or else `BIOROUTER_SERVE_UI` — is used as given or
refused with the same error, never skipped. The variable used to be only the first candidate of
the search, so one naming an empty directory was passed over and `serve` served whatever the
search found next, while the same path given as `--web-dir` was fatal. With neither set, the
resolver looks in a fixed order — locations relative to the executable, then a system-wide path
for the Linux packages — and when it finds none, the error names every path it tried.

## Biorouter Copilot approval in a browser

Start `biorouter serve --computer-use-approval` from an interactive terminal to set a
separate approval passphrase (at least 16 characters). Enter it again in the browser's
Biorouter Copilot approval field when a task requests desktop access. Review the named model,
data destination, and backend host before allowing the task. Public-model acknowledgement
also covers visible sensitive information leaving the computer. Each new user request
requires approval; internal tool calls continue under that request's grant. Stop revokes it.
Without the flag nobody can approve Copilot in a browser, so the daemon withholds its tools from
the model and refuses a direct call before any card is raised (SD-8).

The launcher reads the passphrase without echoing it, sends only its SHA-256 digest on
stdin with a `computer-use:` scope, and clears the raw passphrase from its own buffer.
The browser sends `X-Computer-Use-Key` only for Biorouter Copilot consent; it does not save the
key. This proof is accepted only by the Biorouter Copilot consent route. Browser cookies and
the ordinary API secret do not establish human consent, and the scoped key cannot change
providers, privacy tiers, or extension permissions. Ten unsuccessful approval attempts
in one minute temporarily block further key checks; wait a minute before trying again.

The controlled desktop belongs to the backend host, not the browser user's device.
A server without an interactive desktop cannot provide Biorouter Copilot. Run
`biorouter doctor --no-update` for runtime and host diagnostics without capturing or
controlling the desktop. Unattended launches cannot configure the approval key through
argv, environment variables, a file, or piped input.

## Related documentation

- [Reaching a private chat from a script](programmatic-session-access.md) — what `X-Secret-Key` does *not* prove, and the capability header a private session additionally requires.
- [Decisions behind `biorouter serve`](serve-decisions.md) — why each of the above was chosen.
- [Browser access](browser-access.md) — using the command.
- [Choosing the provider and model](browser-access.md#choosing-the-provider-and-model) and [updating from the page](browser-access.md#updating-from-the-page): the same two mechanisms as the person on the page sees them.
- [Privacy tiers](../security/privacy-tiers.md) — the classification the serving path must not weaken.
- [Environment variables](../configuration/environment-variables.md) — `BIOROUTER_SERVE_UI` and neighbours.
