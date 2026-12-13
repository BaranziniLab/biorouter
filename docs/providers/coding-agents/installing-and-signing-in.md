# Installing and signing in

> **What this is.** How to get **Claude Code** or **Codex** working in BioRouter: install the
> vendor CLI (yourself, or with the **Install** button after you see its command), sign in by
> running the vendor's own command yourself, and read the four states the
> settings card can report. Also covers the escape hatch for a binary BioRouter cannot find.
> **Status:** Current.
> **Audience:** end users setting up either provider, and maintainers diagnosing a card that will
> not go green.

These two providers have no API key to paste. They use a subscription you already pay for, through
a CLI you install once and sign in to once. BioRouter's part is small and deliberately limited: it
finds the binary, asks it whether it is signed in, and starts it. It never performs the sign-in
and never handles the credential — see [why](#why-biorouter-does-not-sign-you-in) below, and
[the compliance page](compliance.md) for the terms that make it a requirement rather than a
preference.

## Step 1 — install the CLI

Run whichever you want, in your own terminal:

```bash
# Claude Code — the `claude` CLI
curl -fsSL https://claude.ai/install.sh | bash

# Codex — the `codex` CLI (needs Node.js)
npm install -g @openai/codex@latest
```

Installing another vendor's toolchain is your decision, so BioRouter never runs an installer
unasked. You can also install from BioRouter, in one of two places:

- **The agent's row.** In **Models** > **Chat models**, an agent that is not installed shows its
  install command with an **Install** button. The button runs that same command, on this
  computer, and then checks again.
- **A chat.** Ask a chat to install Claude Code or Codex. It opens a card that shows the command
  and an **Install** button, and the chat carries on once the CLI is found. Choose **Not now** to
  leave it. The chat cannot install anything until you press the button.

The button is offered only where it would run on the computer BioRouter runs on. With an external
backend, or in a browser connected to `biorouter serve`, the row and the card show the command to
run in a terminal on that computer instead. The commands are the ones above on macOS and Linux;
on Windows, Claude Code installs with `npm install -g @anthropic-ai/claude-code`.
`biorouter doctor --fix claude` or `--fix codex` starts a terminal session briefed on the same
command.

## Step 2 — sign in, yourself

```bash
claude auth login
codex login
```

Sign in with the **subscription** you want to use — a Claude Pro/Max plan, or a ChatGPT plan. Both
commands open the vendor's own browser flow. A chat can ask you to sign in too: its card shows the
command and a terminal to run it in, and the chat carries on once the CLI reports you signed in.
The card never runs the sign-in for you. A CLI signed in with an API key closes the card too, but
the chat is told it is not signed in for Biorouter, which runs these providers only on a
subscription, and is given the command that signs in with yours. Once you sign in, the
credential is stored by the vendor's CLI, where only that CLI reads it:

| | Claude Code | Codex |
| --- | --- | --- |
| macOS | The Keychain, service `Claude Code-credentials` | `~/.codex/auth.json` |
| Linux and Windows | `~/.claude/.credentials.json` | `~/.codex/auth.json` |

> **Note.** On macOS there is no `~/.claude/.credentials.json`, so its absence proves nothing
> about whether you are signed in. Check with `claude auth status` instead.

Claude Code's store can be moved: with `CLAUDE_CONFIG_DIR` set, it keeps `.credentials.json` in
that folder, and on macOS names its Keychain item after the folder. Biorouter uses this, and
Codex's `CODEX_HOME`, to keep each extra account in a folder of its own.

## Step 3 — pick the provider in BioRouter

Choose **Claude Code** or **Codex** in the model picker (**Switch models**, from the model chip under
a chat's message box), exactly as you would any other provider. A signed-in agent is listed there
even if you have never used it in BioRouter, and choosing it saves its one setting first. The
switch applies to that chat, and to new chats only if you tick **Also use for new chats**.

You can also set it up in **Models** > **Chat models**: on the **Public** tab,
the agent's row under "AI agents · your subscription" offers **Use Claude Code** or **Use Codex**,
then asks for a model. There is no key to enter. The only setting either provider has is the name or
path of its executable, which defaults to `claude` and `codex` respectively.

> **Which models you can pick depends on your CLI version.** Codex lists the signed-in account's
> models. Biorouter puts GPT-6.2 Sol first when the account offers it and uses the CLI's own
> default otherwise. Codex 0.177.4 reported GPT-6.3 Astra as its default in the 2026-12-13
> listing. Claude Code lists the models it offers, with Opus 5.5 first when available. An
> explicit saved choice stays selected.
>
> | Model | Minimum CLI or observed version |
> | --- | --- |
> | `claude-opus-5-5` (the Claude Code default) | `claude` **2.1.280** |
> | `claude-fable-5-2` | `claude` **2.1.321** |
> | `claude-sonnet-5-5` | `claude` **2.1.284** |
> | `claude-haiku-5-5` | `claude` **2.1.293** |
> | `gpt-6.3-astra` | Minimum unverified. Listed by `codex-cli` 0.177.4. |
> | `gpt-6.2-sol` (Biorouter's preferred Codex model), `gpt-6.2-astra`, `gpt-6.1-terra`, `gpt-6.1-sol` | Minimum unverified. All four listed by `codex-cli` 0.174.0. |
> | `gpt-6-astra` | `codex-cli` **0.153.4** |
> | `gpt-6-sol`, `gpt-6-luna` | `codex-cli` **0.156.1** |
>
> On an older CLI the turn fails with the vendor's own message, which BioRouter shows you verbatim.
> For Sol and Luna that message says the model "is not supported when using Codex with a ChatGPT
> account", which sounds like a plan limit but is not; BioRouter adds a line saying so. Each CLI has
> its own remedy: for Claude Code, `claude update` (or updating the Claude desktop app); for Codex,
> `codex update`, or re-running step 1's `npm install -g @openai/codex@latest`. The **Update**
> button on the agent's row runs the same command for you ([updating the CLI](#updating-the-cli)). Check what you have
> with `claude --version` or `codex --version`. All three GPT-5.6 models ran on Codex 0.153.4
> in the earlier checks. Fable 5.1, Sonnet 5 and Haiku 4.5 left the Claude Code picker when the CLI
> stopped listing them, and still run in a chat that already uses one or when you type the id.
> Details, including the exact messages, are on
> [which models you can pick depends on the CLI version](how-it-works.md#which-models-you-can-pick-depends-on-the-cli-version).

## The four states a card can show

BioRouter asks each CLI what it thinks its own situation is, over
`GET /coding_agents/status`, which reports a row for **both** providers whether or not either is
installed. Each row carries the resolved path, the raw `--version` line, the credential state, and
the exact command to run when you need to act.

| State | What it means | What to do |
| --- | --- | --- |
| **Not installed** | The executable is not on any path BioRouter searches. | Press **Install**, or run the install command in step 1. If it is already installed somewhere unusual, [pin its path](#when-biorouter-cannot-find-the-binary). |
| **Installed, not signed in** | The binary is there; no credential is stored. | Run `claude auth login` or `codex login` yourself, in a terminal. |
| **Signed in with an API key** | The CLI works, but it is authenticated with a metered API key rather than a subscription, so every turn would be billed per token. **The provider refuses to run.** | Sign in with your subscription instead — or use the ordinary metered provider for that vendor (`anthropic`, `openai`), which is what an API key is for. |
| **Ready** | Signed in on a subscription. | Nothing. |

A fifth outcome exists and is not a state you can fix by guessing: **indeterminate**. It appears
when the probe ran but its output could not be understood — malformed JSON from
`claude auth status`, an `auth.json` with no `auth_mode`, an unrecognised mode, or a
`codex login status` that reported a problem (typically an expired refresh token behind a
still-well-formed file). The card carries the reason, and BioRouter says it does not know rather
than telling you to log in when you already are.

> **Why the API-key state is a refusal and not a fallback.** These providers exist specifically to
> use your own plan, and they remove API credentials from the environment they start. Falling back
> would bill an account you did not choose for this turn, quietly. If you *want* metered API
> billing, the `anthropic` and `openai` providers do that properly, with usage accounting that
> reconciles.

## Another account

The steps above set up your **main** account: the Claude Code or Codex setup in your own home
folder, which you also use outside BioRouter. To add a second one, such as a lab plan beside a
personal one, open the `⋯` menu on the provider's row on the Models page and choose
**Add another account**. Give it a name and choose **Add and sign in**. BioRouter keeps the
account in a folder of its own and shows a **Sign in** button: it opens a terminal window inside
BioRouter that runs `biorouter models profile login <account>`, which runs the vendor's own
sign-in for that folder only, in your browser. Where the button cannot work (a browser connected to
`biorouter serve`, or an external backend), the command shows as text for a terminal on the
computer running BioRouter.

The main account keeps no Sign in or Sign out button: you sign it in and out yourself, as above.
Naming, signing out, removing and where each account's sign-in is stored are covered in
[Several accounts](../several-accounts.md).

## Updating the CLI

Each installed agent's row has an **Update** button. It runs the vendor's own updater
(`codex update` or `claude update`), which decides for itself how the CLI was installed, then
reads the version and the model list again and says what changed, for example
"Updated to codex-cli 0.175.0." It runs only because you pressed it: a chat can ask for the same
update, but only through an approval card that you answer yourself, and Auto mode or "Always
allow" never answers it for you. The updater stops after 5 minutes, or when you press Stop in the
chat that asked for it.

In a browser connected to `biorouter serve`, the button is shown disabled, because the server
cannot tell that a person pressed it. Run the update command in a terminal on the server instead.

## Why BioRouter does not sign you in

Anthropic's terms are explicit that third-party developers may not offer Claude.ai login or route
requests through Free, Pro, or Max plan credentials on behalf of their users, and OpenAI's
position on third-party use of a ChatGPT plan could not be confirmed from any first-party source.
BioRouter therefore surfaces the vendor's own command for you to run, and the credential stays
between you and the vendor. For an account you add in BioRouter, the same command is what runs
when you click **Sign in**: BioRouter starts it in its own terminal, and you still sign in on the
vendor's own page. It is never seen, stored, brokered, proxied or transmitted by
BioRouter. The signed-out message says so in as many words, and a test pins that sentence so it
cannot be edited away. The full reasoning, with the terms quoted, is on
[the compliance page](compliance.md).

## When BioRouter cannot find the binary

`biorouterd` is launched by the desktop app with a truncated `PATH`. On macOS a GUI app's
inherited `PATH` excludes `/opt/homebrew/bin`, `~/.local/bin` and every npm prefix, so a CLI your
terminal finds instantly can still be invisible. BioRouter compensates by searching its own
augmented path, including npm prefixes — but toolchain managers install outside all of it. If you
use **nvm, volta, bun or asdf**, pin the full path:

| Provider | Config key | Default |
| --- | --- | --- |
| Claude Code | `CLAUDE_CODE_COMMAND` | `claude` |
| Codex | `CODEX_COMMAND` | `codex` |

Set it in provider settings, or in
[`config.yaml`](../../configuration/config-file-reference.md). A value containing a path separator
is taken verbatim and is not looked up; a pinned path that does not exist is **not** silently
replaced by a search, so a typo reports "not installed" rather than running some other binary.
Find the real path with `which claude` or `which codex` in the terminal where it works.

> **Note.** Each provider declares exactly one required config key, with a default, and that shape
> is deliberate: a provider with no config keys at all would report `is_configured: false` forever
> and never appear in the model picker. `llamacpp` solves the same problem the same way with
> `LLAMACPP_PORT`.

### What "Configured" means for these two

A saved key is necessary but not sufficient. `GET /config/providers` reports a coding agent as
configured only when its key is saved **and** the command it names resolves — the same lookup
`GET /coding_agents/status` uses for its **Not installed** state, so the pill and the
**Configured** check on one row can no longer disagree. Point `CODEX_COMMAND` at a path that does
not exist and the row loses its check; the model picker keeps Codex in its list, disabled, with
the reason on the row (*"Codex is not installed, or is not on a path Biorouter searches"*),
instead of offering a provider whose bind would fail. Fix the path, or install the CLI and press
**Check again**, and both come back — the re-check re-reads the provider list as well as the
status.

A row says one thing about itself. A ready agent that is configured shows **Configured** alone; the
**Ready** pill shows until the agent is set up, and every state that needs attention keeps its pill.
In an open row the CLI's version is a line of its own, and where the CLI lives is that line's tooltip.

Sign-in is deliberately **not** part of "configured" for the Claude Code and Codex rows. Learning
it means running the CLI, and `GET /config/providers` runs for every provider on every settings
open, under the three-second budget described below. The pill says whether you are signed in; a
turn that reaches a signed-out CLI fails with the vendor's own login command.

A named profile (such as `claude_code@work`, signed in with `biorouter models profile login`) is
the one exception: its row is configured only while its own account home is signed in, so
`GET /config/providers` asks each named profile's sign-in on every call. It takes a kept answer
when there is one (see [How long an answer is kept](#how-long-an-answer-is-kept)), so a
profile costs at most one check per window, not one per call.

## Verifying from the command line

```bash
# what BioRouter will see, per provider (no secret key needed on this route)
curl -s http://127.0.0.1:3000/coding_agents/status | jq

# what each vendor CLI says about itself
claude auth status
codex login status
```

The port is `3000` for a `biorouterd` you started yourself; the desktop app starts its own daemon
on an **ephemeral** port, so query that one only through the app.

A read of `GET /coding_agents/status` with nothing kept runs both CLIs (a version and a sign-in
check each), so it takes a moment: a cold `claude` start was measured at about 3.5 seconds, and
the probe's own ceiling is 20 seconds per CLI. This is why the sign-in check of the Claude Code and
Codex rows is *not* part of `GET /config/providers`, which builds every configured provider under
a three-second budget.

### How long an answer is kept

The daemon keeps what each CLI said (its version, and its sign-in) for a short while, so a page
that reads the status every time it opens does not start four processes each time:

- A ready answer (a version line, or a subscription sign-in) is kept for 30 seconds.
- Anything else (signed out, signed in with an API key, no answer) is kept for 5 seconds, because
  you are probably fixing it right now.
- The time counts from when the CLI answered, and reads that arrive while a check is running
  wait for that one check rather than starting another.

So a change you make in a terminal (a sign-in, a sign-out, an update) can take up to 5 seconds to
show on a page that opens, or 30 seconds when the kept answer was a ready one. **Check again**
(**I've signed in** on a signed-out row) shows it at once: it asks with `?refresh=true`, which
drops every kept answer for both CLIs, named profiles included, and asks both CLIs now. The
re-read after an update, **Try again** after a failed check and the Configure dialog's check
after a save ask the same way, and updating a CLI from Biorouter drops what was kept about it.

```bash
# ask both CLIs now, whatever was kept
curl -s 'http://127.0.0.1:3000/coding_agents/status?refresh=true' | jq
```

Every other check (a provider's own credential check, the Models page's checks, the model list's
sign-in check) asks the CLI as it is, and what it finds replaces the kept answer.

## Related documentation

- [How the coding-agent providers work](how-it-works.md) — what happens after the card goes green,
  including how the binary is located and how the run is kept on your subscription.
- [Several accounts](../several-accounts.md): a second Claude Code or Codex account beside your
  main one, signed in from the app.
- [Compliance: vendor terms, BAA and PHI](compliance.md) — the terms behind the sign-in policy,
  and the hard rule that no protected health information may reach either provider.
- [What the child agent may not do](child-agent-isolation.md) — what the spawned CLI is and is not
  allowed to touch on your machine.
- [Performance, limits and known gaps](performance-and-limits.md) — why the first response feels
  slower than an API provider's.
- [Choosing a model provider](../../getting-started/choosing-a-model-provider.md) — the other
  providers, and what an API key buys you instead.
- [Environment variables](../../configuration/environment-variables.md) — the two command keys
  among all other configuration.
- [Common problems and fixes](../../troubleshooting/common-problems-and-fixes.md) — general
  troubleshooting for the app and the daemon.
