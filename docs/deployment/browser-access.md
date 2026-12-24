# Reaching Biorouter from a browser

> **What this is.** The user-facing guide to `biorouter serve` — starting Biorouter so it can be
> used from a web browser, on your own machine or on a shared host, and what a browser session
> can and cannot do.
> **Status:** Current.
> **Audience:** end users and operators running Biorouter without the desktop application.

Biorouter normally runs as a desktop application. `biorouter serve` runs the same interface in a
browser instead: it starts the `biorouterd` daemon, points it at the built interface, and prints a
URL to open. The daemon serves the interface and the API on one origin, so nothing is proxied and
everything the desktop application does over a WebSocket — workspace control, live app agents —
works unchanged.

Use it when you have no desktop application (a Linux server, a container, a machine you only reach
over SSH), when you want Biorouter's compute on a different machine from the one you are typing on,
or when you simply prefer a tab. If you are deploying it as a long-running service, read this page
first and then [Headless Linux deployment](headless-linux.md).

---

## Quickstart

Start Biorouter and choose a provider and model in the browser. With no provider configured,
you'll see the desktop provider catalog if the host allows setup. The Local, Institutional and
Public tabs help you choose where your data goes. If the host manages providers, the first page
explains why and gives you the command to run on the serving machine.
See [Choosing the provider and model](#choosing-the-provider-and-model).

```bash
biorouter serve --open
```

`serve` prints the address to open and stays in the foreground:

```text
  Biorouter is serving at

      http://127.0.0.1:8765/?t=1f4c9e02…

  The token above is shown once, and is new on every launch.

  Choose the model in the browser, or here with `biorouter configure`.
  Dictation: no speech model; run `biorouter dictation install`
  Press Ctrl-C to stop.
```

`--open` opens your browser at that address. It hands the browser a page only your account can
read, which carries the address, and never the address itself: a browser's command line can be
read by other accounts on the machine, and the address works for anyone until `serve` stops.
On a non-loopback bind without `--public-url`, it leaves the browser closed and prints the
SSH tunnel instructions instead.
Without `--open`, copy the URL, including the `?t=` part, which is what authenticates you. The
banner prints that part only to a terminal and only for a token made for this launch; anywhere else
it prints the address without it and says how to show it (see
[Where the token is printed](#where-the-token-is-printed)). `Ctrl-C` stops the daemon and frees the
port; so does stopping `serve` any other way (see [Stopping it](#stopping-it)).

`biorouter headless` is an accepted alias for `biorouter serve` and behaves identically. It is the
name the retired standalone binary was known by, kept so older instructions still land in the right
place.

## The command and its options

```bash
biorouter serve [--host <addr>] [--port <n>] [--token <t>] [--no-token] [--print-url] [--no-dictation-install] [--web-dir <dir>] [--public-url <url>] [--computer-use-approval] [--folder-access-approval] [--allow-public-decision-models] [--open]
```

| Option | What it does | Default |
|---|---|---|
| `--host <addr>` | Address to bind. Anything reachable from another machine requires a token. | `127.0.0.1` |
| `-p, --port <n>` | Port to listen on. | `8765` |
| `--token <t>` | Use this access token instead of generating a fresh one. It is trimmed, and an empty or blank value is refused before anything starts. The flag stays on the command line, where other accounts can read it, and `serve` prints a note saying so; `BIOROUTER_BROWSER_TOKEN` does not. | A new random token each launch |
| `--no-token` | Serve with no access token. Refused for a non-loopback bind, and cannot be combined with `--token`. | Off |
| `--print-url` | Print the address with its access token wherever the output goes, with a note when it is not a terminal. See [Where the token is printed](#where-the-token-is-printed). | Off |
| `--no-dictation-install` | Stop browsers on this daemon from installing speech models. The host can still install them with `biorouter dictation install`. `BIOROUTER_DICTATION_BROWSER_INSTALL=false` and managed policy also stop browser installs. | Off |
| `--web-dir <dir>` | Directory holding the built interface. It must contain an `index.html`, or `serve` refuses to start. Takes precedence over `BIOROUTER_SERVE_UI`. | `BIOROUTER_SERVE_UI` if set, otherwise found automatically — see [When the interface cannot be found](#when-the-interface-cannot-be-found) |
| `--public-url <url>` | The `https://` address a reverse proxy serves the interface at, path prefix included. `serve` prints it as the address to open, and the live views accept connections from it. Takes precedence over `BIOROUTER_PUBLIC_URL`. See [Behind a reverse proxy](#behind-a-reverse-proxy). | None |
| `--computer-use-approval` | Set a Biorouter Copilot approval key of at least 16 characters at a hidden terminal prompt. A person types it in the browser to approve a Biorouter Copilot task. It is never saved, and `serve` refuses the flag without an interactive terminal. Without it nobody can approve Copilot in the browser, so its tools are not offered to the model at all ([SD-8](serve-decisions.md#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click)). | Off |
| `--folder-access-approval` | Set a separate folder approval key the same way. A person types it in the browser's **Folder approval key** field to allow or revoke a chat's access to a folder outside its working folder. See [External folder access](../security/folder-access.md#browser-setup). | Off |
| `--allow-public-decision-models` | Let a person in the browser make a new chat public by choosing a public decision model before its first message. Without it the daemon refuses that choice and saves nothing. See [SD-16](serve-decisions.md#sd-16-a-keyless-daemon-makes-no-chat-public-by-a-decision-model-unless-its-operator-allows-it). | Off |
| `--open` | Open a browser once the server is ready, through a page only your account can read. | Off |

The default port is `8765` rather than `3000` deliberately: `3000` is `biorouterd`'s own default, so
a `serve` default of `3000` would collide with the daemon the command starts.

> **Note.** `serve` starts its **own** daemon, with its own secret, separate from the one the
> desktop application runs. The two share the on-disk session store, so past conversations are
> visible from both, but a turn running in one is not visible to the other. Having the desktop
> application open does not mean `serve` is talking to it.

## Stopping it

Stop `serve` with `Ctrl-C` in its terminal, or by sending it `SIGTERM` — `kill <pid>`, which is
also what `systemctl stop` and most process managers send. Either way `serve` stops the daemon it
started and frees the port: it asks the daemon to shut down, gives it ten seconds to finish, then
kills it. A second `Ctrl-C` skips the wait.

With no browser tab open the daemon is gone in a fraction of a second. With one open, expect the
full ten seconds and the line `biorouterd did not finish within 10s … killing it.` — the interface
always keeps a request waiting on the daemon, and a graceful shutdown waits for it. That is
expected, not a fault. The one thing a daemon stopped that way skips is shutting down a
llama-server it started for a local model; the next Biorouter launch cleans that up.

This is more than tidiness. The daemon honours the access token for as long as it runs, so
stopping `serve` is how you revoke the address it printed.

If `serve` itself is killed outright (`kill -9`) it cannot stop anything, so on macOS and Linux the
daemon watches for that: it notices within a second that its parent has gone and shuts itself
down, taking at most ten seconds more. On Windows there is no such watch — `Ctrl-C` reaches both
processes, but if `biorouter.exe` is ended some other way, from Task Manager for example, end
`biorouterd.exe` as well.

## The access token

A browser cannot send an authentication header on its first request, so the address `serve` prints
carries a credential instead.

- **It is minted per launch** — 32 random bytes, printed as 64 hexadecimal characters in the URL's
  `?t=` parameter, and different every time. A terminal shows it once, in the banner; elsewhere
  `biorouter serve url` reads it back for the account running `serve` (see
  [Where the token is printed](#where-the-token-is-printed)).
- **Opening the address exchanges it for a cookie.** The daemon validates the token, sets an
  `HttpOnly`, `SameSite=Strict` session cookie named for its port, `biorouter_session_<port>`
  (also `Secure` when the browser reached the address over `https`), and answers a short page
  that moves the browser on to `/`. The token then disappears from the address bar and from the
  tab's back and forward list, and it is not in the `Referer` of anything the page later loads. A
  page rather than a redirect, because a redirect would lose the cookie when the address was opened
  from a file, which is how `--open` opens it. The port is in the name because a browser keeps
  cookies by host, not by port: with one fixed name, a second `serve` on the same machine replaced
  the first one's cookie, and the first page then asked for its token again. The daemon still
  accepts the plain `biorouter_session` that earlier versions set, so a browser keeps its session
  across an upgrade when the token stays the same.
- **It is not used up.** The exchange works every time the token is presented, from any browser,
  until the daemon stops — so a second browser, a colleague, or the same browser after it has
  discarded the cookie can all open the same address. Anyone holding the address can do the same,
  and stopping `serve` is how you revoke it ([decision SD-9](serve-decisions.md#sd-9--the-launch-token-works-until-the-daemon-stops-it-is-not-single-use)
  records why it is not single-use).
- **The cookie gates the document, and authenticates nothing else.** It is not accepted as
  authentication on any API route. From the moment the page loads, the interface presents the
  daemon's secret key as a header, exactly as the desktop application does. Its one other effect
  narrows rather than admits: it tells the daemon a request came from the page it served, which
  decides whether private chats and knowledge bases are listed there
  ([decision SD-10](serve-decisions.md#sd-10--the-served-interface-keeps-its-operators-reach-on-listings-and-knowledge-bases-and-gains-nothing-else)).
- **Opening the address without the token** returns a short page saying the link needs its access
  token. Open the full address, `?t=` included: the one the terminal showed, or the one
  `biorouter serve url` prints.

If **Opening Biorouter** does not advance automatically, choose **continue here**. If Biorouter accepts the token but says the address differs, open the host and path it names with the token from the full launch address. Retrieve that address privately on the host with `biorouter serve url` as the account that started the server. Pass `--port` for another port. Keep the address out of chat, logs and screenshots.

To keep one address working across restarts — a bookmark, or a service that restarts — pass the
same token each time with `--token <t>`, or set `BIOROUTER_BROWSER_TOKEN` in the environment `serve`
runs in. `serve` trims it, hands it to the daemon, and says on the banner that the token came from
there rather than claiming it is new; `--token` wins when both are set. A blank `--token` is
refused, while a blank variable reads as unset and a fresh token is made. A token holding a `;` or
a control character is refused from either place, because the browser keeps the token in a cookie
that cannot carry those. The printed address percent-encodes the token, so a space, `&`, `#` or `+`
in it reaches the daemon intact. A service
unit should use the variable, from a file only the service user can read, rather than the flag,
which `ps` shows to every user on the host. Treat that value like a password: anyone who has it has
the same access you do.

### Where the token is printed

The address works for anyone who has it until `serve` stops, so `serve` prints it whole only to the
person who has to open it. Its output is often a log: under systemd it is the journal, which other
accounts can read (on Ubuntu, the `adm` group), and it is kept across restarts.

| The token came from | Output is a terminal | Output is a log, a pipe or a file |
|---|---|---|
| Made for this launch | Printed | Left out |
| `--token` or `BIOROUTER_BROWSER_TOKEN` | Left out, since you already have it | Left out |
| Any of these, with `--print-url` | Printed | Printed, after a note that it will be kept there |

Where the token is left out, the banner prints the address without it, says where the token came
from, and names the command that shows the whole address:

```text
  Biorouter is serving at

      http://127.0.0.1:8765/

  The access token is the value of BIOROUTER_BROWSER_TOKEN. It is not printed here, so it stays out of logs.
  To show the whole address, run `biorouter serve url` on this computer, as this account.
```

`biorouter serve url [--port <n>]` prints the address a browser opens, token included: the proxy's
with `--public-url`, and for a network bind the `http://127.0.0.1:<port>/` end of the SSH tunnel.
`serve` keeps that address in a file only its account can read (in Biorouter's state folder, mode
`0600` in a folder of mode `0700`), and removes it when it stops. Run it as the account that runs
`serve`, with the port `serve` listens on. What it prints is on your screen, and in any recording of
the session, so run it where you would type a password. Reading the address out of a service log is
never the way to get it, and with this rule there is nothing there to read.

`--no-token` turns the gate off entirely. It is accepted **only** for a loopback bind, where the
only callers are processes on the same machine, and `serve` prints a line saying so:

```text
  No access token: anything that can reach this port can use it.
```

## Reaching it from another machine

The default bind is `127.0.0.1`: reachable from a browser on the same machine and from nowhere
else. Exposing the port is an explicit act.

```bash
biorouter serve --host 0.0.0.0
```

With a wildcard bind and no `--public-url`, `serve` prints the SSH tunnel command and the
`http://127.0.0.1:8765/` address to open on your computer, with its token where
[the token is printed](#where-the-token-is-printed), and otherwise says to run
`biorouter serve url` on the remote host for it. It does not offer a plain
HTTP network address as a browser link. In a container it names the published host port instead.
Browser access from another machine requires an HTTPS proxy or an SSH tunnel: the plain HTTP
network address refuses the interface and apps, even with a valid access token.

A token is **mandatory** on any non-loopback bind. Passing `--no-token` alongside one does not
warn, it refuses:

```text
--no-token cannot be combined with --host 0.0.0.0, which is reachable from other machines.
Either bind a loopback address (the default), or drop --no-token and open the URL this command prints.
```

### What exposing the port means

Understand the posture before you take it. A browser session that has authenticated is **as capable
as the desktop application**: it drives an agent that runs shell commands, reads and writes files,
and reaches whatever extensions are configured — all on the serving machine, as the user who
started `serve`.

- **There is no transport encryption.** `serve` speaks plain HTTP. Over an untrusted network the
  token and everything else are readable in transit. Browser access from another machine requires
  a TLS-terminating reverse proxy or an SSH tunnel. The proxy must pass the browser's
  `Sec-Fetch-*` request headers through; [Behind a reverse proxy](#behind-a-reverse-proxy) and the
  [headless Linux guide](headless-linux.md#decide-who-can-reach-the-port) have the configuration.
- **There is one credential and no user accounts.** Everyone who opens the address is the same
  user, with the same files and the same history. Biorouter has no notion of separate accounts
  here.
- **Restrict who can reach the port.** A host firewall rule or a cloud security group scoped to the
  addresses that need it is worth more than the token alone.
- **The interface and apps require localhost or HTTPS.** Opened as `http://192.168.x.y:8765`,
  both are refused with TLS or SSH guidance, even with a valid browser token or cookie. A browser
  applies the protections that keep one app's script away from another app and from the interface's
  secret only at a secure address. Refusing the interface also protects it from an old app tab left
  open during an update (see [Apps share the interface's origin](#apps-share-the-interfaces-origin)).
  Use the SSH tunnel below, which opens Biorouter as `localhost`, or the TLS proxy above.

For one person on one remote machine, the safest option is not to expose the port at all — leave
the bind on loopback and forward it over SSH:

```bash
ssh -N -L 8765:127.0.0.1:8765 user@remote-host
```

Then open the URL `serve` printed on the remote host, unchanged, in a local browser, or the one
`biorouter serve url` prints there when the banner left the token out. For a shared
host meant to stay up, see [Headless Linux deployment](headless-linux.md).

### Behind a reverse proxy

Put an HTTPS reverse proxy in front of a loopback bind, and tell `serve` the address people open:

```bash
biorouter serve --port 8765 --public-url https://biorouter.example.org/
```

The interface also works under a path on a shared hostname. The proxy must remove the path prefix
before it forwards the request, and pass WebSocket upgrades through:

```bash
biorouter serve --port 8765 --public-url https://hub.example.org/biorouter/
```

`--public-url` does three things:

1. `serve` prints that address as the one to open, with the access token where
   [the token is printed](#where-the-token-is-printed); `biorouter serve url` prints it whole.
2. The live views accept a connection from a page at that address. Without it, they accept only a
   page whose address matches the `Host` and `X-Forwarded-Proto` headers the daemon receives,
   which a chain of proxies may not preserve.
3. The access cookie is limited to that path, so it is not sent to other servers on the same
   hostname. A valid link opened at any other address therefore cannot keep you signed in, and the
   page says *This is not the address Biorouter was started with* and names the declared one.

The proxy must pass the browser's `Sec-Fetch-*` request headers through, which proxies do unless
configured to remove them. The browser sends them only to an `https` or loopback address, and the
daemon serves the interface to another address only when they arrive. Open the address with its
trailing slash: the interface loads its files relative to it.

Keep audio request bodies in the proxy's memory. On the Biorouter nginx location, set
`client_body_buffer_size 512k;` or `proxy_request_buffering off;`. With nginx's stock 16 KiB
buffer, audio chunks larger than 16 KiB are written to a temporary file. Keep a request body
limit of at least 512 KiB plus headers; nginx's 1 MiB default is enough for Biorouter's 512 KiB
chunks. HTTP/2 between the browser and proxy also keeps several open tabs from exhausting the
browser's HTTP/1.1 connections. For a path prefix, end both `location` and `proxy_pass` with `/`
so nginx removes the prefix before forwarding. For example:

```nginx
location /user/a/biorouter/ {
    client_body_buffer_size 512k;
    proxy_pass http://127.0.0.1:8765/;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

Keep `/tool_bridge/` on the local daemon. Exclude it from the reverse proxy, including when
Biorouter is served under a path prefix.

The page warns once per browser origin before its first microphone recording. The permission
covers every page at that origin, including Biorouter applications and notebook outputs. Choose a grant
for one visit unless you trust every page there. Chromium applies Biorouter's app-page microphone
header to each app document, but a same-origin popup can still use a lasting grant. Firefox and
Safari do not enforce that header. The notice applies behind a path prefix too, where other pages
on the proxy can share the origin.

#### JupyterHub

With [jupyter-server-proxy](https://jupyter-server-proxy.readthedocs.io/), each person's server can
start Biorouter and serve it at `https://<hub>/user/<name>/biorouter/`. `{base_url}` below is the
server's own prefix, for example `/user/alice/`; replace `hub.example.org` with the hub's hostname.

Whether to keep the access token depends on who else can reach the server's loopback port:

- **Each server runs in its own container** (KubeSpawner, DockerSpawner). Only the hub's proxy
  reaches the port, and the hub's login protects the address, so `--no-token` is reasonable:

  ```python
  c.ServerProxy.servers = {
      "biorouter": {
          "command": [
              "biorouter", "serve", "--port", "{port}", "--no-token",
              "--public-url", "https://hub.example.org{base_url}biorouter/",
          ],
          "timeout": 60,
      },
  }
  ```

- **Servers share one machine** (the default LocalProcessSpawner, The Littlest JupyterHub). Every
  other account on that machine can reach the loopback port and would use Biorouter as you, so
  keep the token. Put a token in a file only you can read, pass it with `BIOROUTER_BROWSER_TOKEN`,
  and open `https://hub.example.org/user/<name>/biorouter/?t=<token>` once. The cookie that address
  sets lasts until the server stops.

  ```python
  import pathlib

  token_file = pathlib.Path.home() / ".config" / "biorouter" / "browser-token"

  c.ServerProxy.servers = {
      "biorouter": {
          "command": [
              "biorouter", "serve", "--port", "{port}",
              "--public-url", "https://hub.example.org{base_url}biorouter/",
          ],
          "environment": {"BIOROUTER_BROWSER_TOKEN": token_file.read_text().strip()},
          "timeout": 60,
      },
  }
  ```

## Choosing the provider and model

**In the browser.** The person who opens the address `serve` printed can choose, add and edit the
host's providers and its default model, in the same catalog the desktop application uses: on the
first page when nothing is configured yet, and later in **Models > Chat models**. Once a provider works, the page continues into the app by itself. Keys you type go to the
serving machine's secret store (on a headless Linux host, the `secrets.yaml` file beside its
configuration), the same place `biorouter configure` puts them, and are never shown again.

**At the terminal.** `biorouter configure` works as before, before or while `serve` runs. A change
made there reaches new chats after `serve` is restarted; a change made in the browser applies at
once. To enter only a provider's key, run `biorouter configure --provider <provider> --secret-stdin`
on the serving machine, as the account that runs `serve`: it asks at a hidden prompt, or reads
`NAME=value` lines from a file you redirect into it, checks the key with the provider, and saves it
only when the check passes. The key never appears on the screen, on a command line or in shell
history. See [the command reference](../cli/command-reference.md#configure).

Three limits, each with a reason:

- **Only the page itself can do it.** A program that holds only the daemon's secret, such as an AI
  agent in one of your chats, cannot change the provider: the daemon also asks for the page's
  session cookie and for the headers a browser adds to the page's own requests. See
  [decision SD-18](serve-decisions.md#sd-18-the-person-in-the-served-page-sets-up-providers-and-an-agent-still-cannot).
- **Only over a secure address.** The browser adds those headers only for an `https` address or
  this machine, so a key typed in the page never crosses a network unencrypted. A page opened at a
  plain `http://` network address says so, and points you first to opening it over `https` or
  through an SSH or SSM tunnel to a loopback address (`ssh -N -L 8765:127.0.0.1:8765 <host>`, then
  `http://127.0.0.1:8765/`), where the page can set up the provider, and otherwise to
  `biorouter configure` on the serving machine.
- **Not with `--no-token`.** Without a token the daemon cannot tell its own page from any other
  program on the machine, so the page tells you to run `biorouter configure` on the host.

What that means for a chat you start in the browser:

- **It starts on the default model**, private or not, with nothing asked of you. Choosing the
  default was the decision.
- **A private model makes it private with its first reply.** The tab you are in keeps working with
  it: the browser tells the daemon which model it runs under, and a chat is open to anything
  running under a model at least as private as the chat.
- **An open chat keeps its model.** In the browser the model menu changes the default for new
  chats. Moving a chat that is already open to another model is a desktop action.
- **The page reaches what the default reaches.** A private chat, including one started in the
  desktop application, opens here only while the default model is private. If you switch the
  default to a commercial model, private chats stay out of reach in the browser until you choose a
  private default again.

The reasoning is recorded as [decision SD-12](serve-decisions.md#sd-12--a-new-chat-starts-on-the-operators-model-without-a-proof-and-nothing-else-does)
and [decision SD-18](serve-decisions.md#sd-18-the-person-in-the-served-page-sets-up-providers-and-an-agent-still-cannot);
the classification system it protects is [privacy tiers](../security/privacy-tiers.md).

## What a browser can and cannot do

One interface bundle serves both the desktop application and the browser, so features arrive in the
browser automatically unless they need something only the Electron desktop shell can provide. What
differs:

| Area | In a browser |
|---|---|
| Chat, sessions, history, extensions, skills, knowledge bases, workflows | Work as they do in the desktop application, for everything public, with two differences that follow from the default model. A new chat starts on the host's default model, and a private chat opens only on a host whose configured model is private — see [Choosing the provider and model](#choosing-the-provider-and-model) and [decision SD-12](serve-decisions.md#sd-12--a-new-chat-starts-on-the-operators-model-without-a-proof-and-nothing-else-does). **Private** chats and knowledge bases appear in History and the Knowledge view only when the provider you configured is private, and being listed does not by itself make a private chat openable — see [decision SD-10](serve-decisions.md#sd-10--the-served-interface-keeps-its-operators-reach-on-listings-and-knowledge-bases-and-gains-nothing-else). |
| Workspace control, several conversations at once, live app agents | Work — these are WebSocket-backed daemon routes, reached on the same origin. |
| Stopping a response, Stop and send | Work in an ordinary chat ([SD-11](serve-decisions.md#sd-11--stop-works-on-a-daemon-with-no-key-steering-does-not-and-a-subagents-tab-stays-the-persons)). |
| Steering a response while it runs | **Not available.** Injecting text into a turn that is already running needs proof that a person acted, which only the desktop application holds. What you type is queued instead and sent when the turn ends, so nothing is lost — it simply does not redirect the answer in flight. |
| A delegated subagent's own tab | **Read-only, and it says so before you try.** The tab shows the subagent's conversation and follows it while it works, but has no composer and no Stop button: sending to a subagent, steering it and stopping it need proof that a person acted, which only the desktop application holds. A note takes the composer's place, and one line takes the Stop button's ([SD-8](serve-decisions.md#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click)). |
| Resetting app data (Settings → Reset → Reset data) | **Not available, and it says so before you try.** A reset deletes chats, knowledge bases and the rest for good, private ones included, so the daemon performs one only for a request that proves a person asked, which only the desktop application can send. The Reset data button is disabled, with a note under it saying why. On the machine running `biorouter serve`, reset from Settings in the Biorouter app there, or remove items from a terminal there with `biorouter session remove`, `schedule remove`, `skill remove` and `extension remove` ([SD-8](serve-decisions.md#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click)). |
| Model and provider selection | **Works**, for the host's providers and its default model, from the page `serve` printed over a secure address. An open chat keeps its model. See [Choosing the provider and model](#choosing-the-provider-and-model). |
| Dictation and Dictionary | The browser records from its own microphone and sends audio to the host running `serve`; that host transcribes it. **Models > Speech models** installs on that host unless the operator uses `--no-dictation-install`, `BIOROUTER_DICTATION_BROWSER_INSTALL=false`, or managed policy. The Dictionary page allows adding, editing, accepting and deleting terms. Publicize, privatize, and settings that raise agent writes or turn chat learning on are done on the host with `biorouter dictionary`. A private add needs private standing. **Show in Finder** is unavailable because the model folder belongs to the host. |
| Crew | **Not available, and it says so before you try.** Opening **Crew** in the browser shows "Crew needs the Biorouter desktop app", and nothing on that page asks the daemon for Crew data. A chat shows no Crew bar. Every Crew action, even listing saved workspaces, needs proof that a person is at this computer, which the desktop application and `biorouter crew` supply themselves; the daemon `biorouter serve` starts never holds it. A Crew request that reaches it anyway is refused with `crew_human_authority_unavailable` and the sentence "Crew isn't available in a browser opened with biorouter serve…", and no setting in the browser changes that. Use Crew in the desktop application, or with `biorouter crew` in a terminal, on your own computer. See the [Crew user manual](../crew/README.md) and [SD-8](serve-decisions.md#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click). |
| Marketplace on Extensions, Skills and Workflows | The browser reads the public registry at `https://biorouter.ucsf.edu/registry.json`. When offline, an available saved or bundled catalog is labelled. Package installation runs on the host. [Selected skill updates](../extensions/skill-updates.md#checking-selected-folders) use the existing person gate and preserve local edits. |
| File and folder pickers | No native dialog. You type a path, and it is a path **on the machine running the daemon**, not on the machine holding the browser. |
| Artifacts and diagnostics bundles | The artifact side panel works as usual. Opening an artifact outside the panel opens a new tab; a diagnostics bundle downloads as a file. A private chat's messages are left out of it while privacy tiers are on, because a browser page cannot prove that a person asked. To include them, run [`biorouter session diagnostics`](../cli/command-reference.md#session-diagnostics-options) with a private model on the machine running `biorouter serve`, and approve that machine's own sign-in. Without both, that file leaves them out too. |
| Sending a region of the preview to the chat, and the agent's screenshot of the panel | **Not available, and it says so before you try.** Both are a picture taken by the desktop application's window, the only thing that can see into the sandboxed frames most previews draw in, and a browser page has no such window. The camera button in the panel's header is disabled and its tooltip says why; an agent that asks for a screenshot is told to read the panel's text instead, which works ([SD-8](serve-decisions.md#sd-8--a-control-that-can-never-work-here-says-so-rather-than-failing-on-click)). |
| The in-app terminal | Not available, because it is an Electron capability. Use a shell on the serving machine. |
| Remote access through the tunnel relay | **Not available.** Opening or closing the remote tunnel needs proof that a person acted, which only the desktop application holds, so the daemon refuses both with a sentence saying why and changes nothing. Its status shows a tunnel's state without the relay address or the tunnel's secret. To reach `serve` from another computer, use an SSH tunnel or a reverse proxy; see [Reaching it from another machine](#reaching-it-from-another-machine). |
| Updating Biorouter | Works from the page. See [Updating from the page](#updating-from-the-page). |
| Installing the CLI, one-click dependency installs | Not available. |
| Desktop niceties — system notifications, spellcheck, dock and menu-bar icons, keeping the machine awake | Not available. |
| Opening a chat in its own window | There is no second window. A new chat opens in the current tab; branching a session into a separate window does nothing. |

### Apps share the interface's origin

Every app you build is served from the same address as the interface, and the interface's page
holds the daemon's secret. An app's code is written by the agent, so the daemon keeps that page
away from it: in supported modern browsers at a secure address, the interface is served only when
the browser opens it as a page. Fetches and frames are refused, it cannot be framed, and it is isolated from any page it opens or that opens
it ([SD-14](serve-decisions.md#sd-14--the-shell-is-served-only-to-a-navigation-while-apps-share-its-origin)).
An app's own page is served the same way and cannot be framed, its run-state and model routes want
a token only that page holds, and a page that opens it in a popup is left without a handle on it,
so one app's script cannot read another app's page.

All of this depends on the browser treating the address as secure: `localhost` or another loopback
address, or `https`. At a plain-HTTP network address a browser sends none of the request headers
these checks read and ignores the opener policy, so an app's script there could read the interface
and every other app. Neither the interface nor apps are served on browser credentials at such an
address; open them through an
SSH tunnel or an HTTPS proxy ([What exposing the port means](#what-exposing-the-port-means)).
The proxy must preserve Fetch Metadata. What a proxy says about the scheme is not consulted: an
old HTTP app tab can forge `X-Forwarded-Proto: https` on a fetch, but cannot forge the browser's
`Sec-Fetch-*` headers, and the browser sends those only to an `https` or loopback address.

Gaps remain even at a secure address: a browser that does not support the `noopener-allow-popups`
opener policy (Chromium-based browsers do) lets an app read another app's page through a popup, a
browser that sends no Fetch Metadata at all (Safari before 16.4) lets an app fetch another app's
page or the interface, and every app shares one `localStorage`. Serving each app on its own origin
is the planned fix. Until then, open apps you did not build yourself in a separate browser profile.

Two properties of browser cookies apply here and no setting changes them. A cookie's path does not
separate pages of one origin, which is why the rules above exist. And a cookie is not scoped by
port: when any page in the browser sends a request to another port of `127.0.0.1`, the browser
attaches the interface's cookie, and an app's access cookie if the path is under that app, for
whatever listens on that port to read. On a shared machine, another account listening on a
loopback port could collect them that way and use them until the daemon stops. App cookies change
each time the daemon starts (and deleting an app retires its cookie), and so does the interface's
unless you fixed its token with `--token` or `BIOROUTER_BROWSER_TOKEN`; stopping `biorouter serve`
revokes them all. The port in the interface cookie's name only keeps two daemons on one host from
replacing each other's cookie; the browser still sends both cookies to either port.

## Updating from the page

When a new release is out, an **Update to 1.95.0** row appears at the lower left of the page (and
Settings › Advanced › About › Version says so). Biorouter has already downloaded it in the background
and checked it against the SHA-256 the release publishes. Click the row, then **Restart &
update**: Biorouter installs it, restarts on the same address, and the page reloads by itself on
the new version. Open pages in other tabs or browsers reload too. The address and its token do not
change, and chats, settings and extensions are kept.

| How Biorouter is installed | What the update takes |
|---|---|
| The `biorouter-cli` (or `biorouter`) deb or rpm, with `serve` running as root or with passwordless `sudo` | One click. The package manager installs the new package. |
| The same package, with `serve` running as an ordinary user | The page shows **Updating needs administrator rights on this server** and one command behind a Copy button. An administrator runs it in a terminal on the server; it checks the downloaded file's SHA-256 as root before installing. Then click **Check again** and **Restart**. |
| The macOS app, in a folder your account can write | One click, unless the Biorouter app is open from the same place: quit it first, or let it update itself. |
| Built from source, or on Windows | The page says how to update in one line; nothing installs from the browser. |

A chat that is still working stops when Biorouter restarts; the dialog says how many before you
click. If the new version does not start, Biorouter puts the previous one back, restarts on it,
and the page says "Biorouter 1.95.0 didn't start, so 1.94.1 was put back." with the reason under
**What happened**.

Only the person on the page can install an update. A request that carries the daemon's secret but
not the page's access cookie (an agent's shell, for example) is refused. The decision record is
[SD-19](serve-decisions.md#sd-19-the-person-on-the-page-updates-serve-and-it-comes-back-on-the-same-address).

To update from a mirror instead of GitHub, set `BIOROUTER_SERVE_UPDATE_FEED_URL` in the
environment `serve` starts in, to a URL serving `latest` and `tags/v<version>` documents in the
shape of GitHub's release API. It must be `https`, or `http` on the serving machine itself.

## Troubleshooting

**`port 8765 on 127.0.0.1 is already in use.`** Something else holds the port. Choose another with
`--port <n>`, or stop the other process — on macOS and Linux, `lsof -nP -iTCP:8765 -sTCP:LISTEN`
names it. A `biorouterd agent` holding it is usually left over from a `serve` of version 1.90.3 or
earlier, which left its daemon running when it was stopped by anything other than `Ctrl-C` in its
own terminal.

**`biorouterd exited during startup`, or it never starts listening.** The daemon is started as a
child process and watched while it comes up; if it dies, `serve` reports that rather than pretending
the port is healthy. Run `biorouterd agent` by hand to see its own output, and check that the
configuration it reads is valid.

**`could not start biorouterd`, on Windows.** `serve` starts the daemon that belongs with the CLI
you ran, and finds it either next to that CLI or next to the application the CLI was installed from
(see [When the interface cannot be found](#when-the-interface-cannot-be-found) below for how that is
recorded). If the application has moved or been reinstalled since, run `biorouter setup-path` again
from inside it — `<application folder>\resources\bin\biorouter.exe setup-path`.

**A message does not start a chat.** The composer keeps what you typed, and a notice in the corner
says why. The commonest cause is on the host rather than in the browser — for example *Failed to
configure the selected provider for the new chat: Configuration value not found:
OPENAI_API_KEY* means the default model has no credential on the serving machine. Add the key in
**Models > Chat models** in the browser, or with `biorouter configure` on the host (then restart
`serve` and open the new address it prints). **Copy error** on the
notice copies the daemon's own words, for a bug report.

**The tab says the link needs its access token.** Open the full launch address, including the
`?t=` part. A bookmark made after the browser opened the app may omit it. If you no longer have
that address or the terminal left the token out, run `biorouter serve url` on the host as the
account that started Biorouter. For another port, use `biorouter serve url --port PORT` with
the actual port number. Keep the resulting address private. A restart can change it.

**The tab says this is not the address Biorouter was started with.** The token is valid, but
`serve` was started with `--public-url` naming another address, and the access cookie works only
under that address's path. Use the full address from `biorouter serve url`, including the path
and the `?t=` part. To use the address you are on instead, restart `serve` with
`--public-url` set to it.

**The page loads but nothing connects.** Check that you are on the address `serve` printed. The
live views are WebSockets, and the daemon admits one only from the scheme, host and port the
browser used. Behind a reverse proxy, pass that address with `--public-url` (see
[Behind a reverse proxy](#behind-a-reverse-proxy)). Without it, the daemon works the address out
from the `Host` and `X-Forwarded-Proto` headers, so the proxy must forward the original `Host` and
set `X-Forwarded-Proto: https`, and a chain of proxies that appends `http` to that header refuses
every live view. The daemon logs each refusal as
`rejected workspace WS: cross-origin connect rejected`, with the origin it was given.

**Behind a proxy, an application says "No Biorouter backend" and suggests `biorouterd agent`.**
Biorouter is running: it served the app's page. What failed is the app's live connection, a
WebSocket, which the daemon refused for the reason in the entry above. JupyterHub's chain causes
it when `serve` has no `--public-url`, because the scheme reaches the daemon as `https,http`. Pass
`--public-url` with the address in the browser's address bar (see
[Behind a reverse proxy](#behind-a-reverse-proxy)) and reopen the app. The daemon logs each refusal
as `rejected app agent WebSocket: cross-origin connect rejected`. The banner cannot tell a refused
connection from a daemon that is not running, so its advice to start `biorouterd agent` is for an
exported app opened with no daemon behind it.

**Behind a proxy, the page says to open Biorouter through localhost or HTTPS.** The browser's
`Sec-Fetch-*` request headers did not arrive. Check that the address in the browser is `https`,
and that no proxy in the chain removes those headers.

**Under a path prefix, the page stays on "Loading Biorouter".** The interface's files did not
load. Check that the proxy removes the prefix before forwarding, and that the address ends in `/`.
A bundle built by an earlier release asks for its files at the hostname's root; rebuild it with
`npm run build:web`.

**A file path the agent uses does not exist.** Paths are resolved on the serving machine. When the
browser is on a different computer, its local files are not visible to the agent; copy them to the
serving machine first.

**A private chat or knowledge base you can see in the desktop app is missing from the browser.**
Private chats and knowledge bases are shown in the browser only when the provider `serve` was
started with is itself private, meaning institution-hosted or running on this machine, and only
when `serve` was started with its access token (the default). The desktop app proves a person is at
the keyboard; a browser cannot, so it is given the reach of the model its daemon runs on and no
more. On a private provider the chat is listed, but being listed does not by itself let the
browser open, rename or delete it; when it cannot, open the chat in the desktop app. The reasoning is
[decision SD-10](serve-decisions.md#sd-10--the-served-interface-keeps-its-operators-reach-on-listings-and-knowledge-bases-and-gains-nothing-else).

### When the interface cannot be found

A directory you name is used as named, or not at all. `--web-dir <dir>` wins when it is given;
otherwise `BIOROUTER_SERVE_UI` does, if it is set to anything but blank. Whichever it is must
contain an `index.html`. If it does not, `serve` stops with the same error for both, naming where
the path came from:

```text
no web interface at /srv/biorouter/wbe (expected an index.html there; the path came from BIOROUTER_SERVE_UI)
```

It does not move on to a bundle it found somewhere else. Through version 1.90.3 a
`BIOROUTER_SERVE_UI` with no `index.html` was skipped without a word, and `serve` served whichever
bundle the search below turned up next — one you had not chosen.

With neither set, `serve` searches in a fixed order, and names every location it tried when it
finds none:

1. `web/` beside the installed binaries (a packaged application).
2. `ui/desktop/src/web/` in a development tree.
3. `web/` beside the application a Windows install was made from.
4. `/usr/share/biorouter/web` (where the Linux packages put it).

"Beside" means beside the **real** binary. On macOS and Linux the CLI is installed on `PATH` as a
symlink (`~/.local/bin/biorouter` → the application bundle), and steps 1 and 2 follow that link
before deriving anything from it — otherwise they would name directories in your home folder, which
is what they did in v1.89.5 through v1.90.2.

Windows has no symlink to follow. `biorouter setup-path` — and the in-app "Biorouter CLI Update"
card, which runs it — *copies* `biorouter.exe` into `%LOCALAPPDATA%\Biorouter\bin`, leaving
`biorouterd.exe` and the interface behind inside the application. So the copy also records the
folder it came from, in a small file named `.biorouter-origin` beside itself, and step 3 reads that
back. The same record is how `serve` and `biorouter apps` find `biorouterd.exe`. It is rewritten
every time you install, so updating the application and running `biorouter setup-path` again is what
points the CLI at the new one.

If you move, rename or uninstall the Biorouter application, the recorded folder is stale — it will
be named in the list of places `serve` looked. Run `biorouter setup-path` from the application's own
copy of the CLI to record the new location.

In a development tree, build it first:

```bash
cd ui/desktop && npm run build:web
```

## Related documentation

- [Reaching a private chat from a script](programmatic-session-access.md) — the `X-Caller-Provider` header, for automation that must read or follow a private conversation over the API.
- [Headless Linux deployment](headless-linux.md) — running this as a long-lived service on a Linux server.
- [Decisions behind `biorouter serve`](serve-decisions.md) — why the browser session is shaped this way.
- [How browser-served Biorouter is built](serve-architecture.md) — the architecture, for developers.
- [Privacy tiers](../security/privacy-tiers.md) — the classification system the fixed-model rule protects.
- [Choosing a model provider](../getting-started/choosing-a-model-provider.md) — what to pick before you start serving.
- [Environment variables](../configuration/environment-variables.md) — `BIOROUTER_SERVE_UI`, `BIOROUTER_BROWSER_TOKEN` and the rest.
- [biorouter CLI command reference](../cli/command-reference.md) — every other subcommand.
