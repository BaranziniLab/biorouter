# Permission modes

> **What this is.** A guide to the four permission modes that decide how much autonomy
> BioRouter has when modifying files, using extensions, and performing automated actions, and
> how to switch between them in the desktop app and the CLI.
> **Status:** Current. The four modes and their CLI values match the `/mode` slash command and
> the `BIOROUTER_MODE` setting.
> **Audience:** end users.

BioRouter's permissions determine how much autonomy it has when modifying files, using
extensions, and performing automated actions. By selecting a permission mode you control how
BioRouter interacts with your development environment. You can change the mode before or during
a session. What a change reaches depends on where you make it: see
[where a mode change applies](#where-a-mode-change-applies).

> **Note.** A permission mode is the *user-owned* tier. An administrator can deploy a
> [managed policy](managed-policy.md) that overrides every mode described here, including
> Completely Autonomous, by forcing specific tools to be denied or to require approval. If a
> tool is blocked with *"Blocked by your organization's managed policy,"* that is the managed
> tier, not your mode setting.

## The four modes

The **Mode** column below is the name this guide uses; **Shown as** is the name the desktop
app's mode picker and `biorouter configure` both show; **CLI value** is what you pass to `/mode`.

| Mode | CLI value | Shown as | Description | Best for |
|---|---|---|---|---|
| **Completely Autonomous** | `auto` | Autonomous | BioRouter handles routine actions automatically and still asks before [sensitive operations](#what-still-asks-whatever-your-mode) | Users who want **full automation** and seamless integration into their workflow |
| **Manual Approval** | `approve` | Manual | BioRouter **asks for confirmation** before using any tools or extensions (supports granular tool permissions) | Users who want to **review and approve** every change and tool usage |
| **Smart Approval** | `smart_approve` | Smart | BioRouter uses a risk-based approach to **automatically approve low-risk actions** and **flag others** for approval (supports granular tool permissions) | Users who want a **balanced mix of autonomy and oversight** based on the action's impact |
| **Chat Only** | `chat` | Chat only | BioRouter **only engages in chat**, with no extension use or file modifications | Users who prefer a **conversational AI experience** for analysis, writing, and reasoning tasks without automation |

> **Warning.** Completely Autonomous (`auto`) is applied by default.

> **Note.** Chat Only is the one mode that switches Biorouter Copilot off outright: while it is
> selected, any Biorouter Copilot tool call is refused with *"Chat mode does not run Biorouter Copilot
> tools"* and any grant already held is revoked. The other three modes all still ask (see
> below).

> **Note.** In Manual Approval and Smart Approval modes you will see "Allow" and "Deny" buttons
> in your session windows during tool calls. BioRouter only asks for permission for tools it
> deems are 'write' tools — for example any 'text editor write', 'text editor edit', or
> 'bash - rm, cp, mv' command. Read/write approval makes a best-effort attempt at classifying
> read or write tools, and that classification is interpreted by your LLM provider.

## When nobody answers a card

A card does not wait forever. An external folder card closes after 5 minutes (300 s). A tool
permission card closes after the `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` window, an hour unless
you set it. When the window closes, the call gives up, the tool is not run, and the model is
told why.

The card then turns into one quiet line, **Expired: ask again**, with its buttons gone. Every
window, observer tab and `biorouter serve` browser showing the chat changes at once. A reload
during the turn shows the expiry too, though not always the card: the agent's own permission
card comes back as that same line, while a card a tool call raised (a folder request, say) is
not shown again once it has ended, so only its expiry notice comes back, as one muted line. A
click that lands just after the window closed gets the same line: nothing is approved. To go
ahead, ask again in the chat.

In a terminal, a `biorouter session` chat stops waiting at its prompt and prints the same
sentence, and `biorouter session attach` stops holding your next line for the request and says
so. Each prints one line for the expiry, as do `session watch` and `session send`. The
interactive CLI and its full screen view print it when an answer arrives after the window
closed.

Neither the card nor its expiry is saved with the chat, so History, and a chat opened after its
turn ended, show neither. The tool call's own row records that the prompt expired.

## Direct requests in Completely Autonomous mode

In a desktop chat, a single plain-text instruction sent from the composer can
authorize one matching action during that reply. You can use an existing chat.

| Example request | What it covers |
| --- | --- |
| `Launch Crew` | Connect to your only verified saved connection. If you have several, name one, as in `Launch Crew chen-lab`. |
| `Send "Plots are ready" to #methods on Crew chen-lab` | Send exactly those words to that channel on that connection. |
| `Install biorouter-biomcp from BAAM` | Install a public first-party package for the first time if the listing and checksum match the bundled release. It stays disabled. |

If the action changes or the request is ambiguous, the normal approval rules
apply. [Crew access](../crew/agents-and-chat-access.md#request-one-action-directly)
still requires sign-in and server trust. [BAAM installation](../extensions/installing-an-extension.md#from-a-chat)
keeps enablement, updates and credentials separate.

For an eligible first installation, the agent can call the bundled installer directly even when Code Execution is enabled. A saved **Never allow** for that installer still applies. Scripts and agent shell commands cannot use this one-time authorization.

Auto also asks before recognized deletion commands remove a nonempty file or
symlink directly in your home folder or under Desktop, Documents, Downloads,
Pictures, Movies, Music or Projects, including their system-configured locations.
It checks wildcard deletions there too.
This check covers explicit paths that Biorouter can identify. It cannot predict
every file a script might delete.

A recursive delete also asks when it would remove a folder with work in it from before
the chat. A wildcard, such as `rm -rf scratch/t_*.R`, is judged by the folder it reads and
not by the files it matches, so it asks there too, even when every match is a file the chat
made itself.

The lines of a file that a command writes (`cat > notes.md <<'EOF'`) are read as commands too,
because a shell may run that file later. So a line that looks like a write to a system file,
such as `> /usr was not touched` in a Markdown file written this way, asks. The same line
written with the file tool does not.

## After you decline

When you press **Deny** on the card that asks before a tool call runs, your answer is about
the one operation on the card. The model is told which operation you declined and may not do
the same thing with another command, script or tool. Work that does not need it can go on. If
the rest of the task depends on it, the model says what is left undone and asks you how to go
on. The turn can then end with items still open on its checklist, and they stay there for
your next message. Biorouter does not ask the model to finish them.

When you decline a script, none of it runs. When you decline one call of a script that is
already running, that call does not run, and the script receives your answer as an error. A
script that catches errors can go on to its other calls, each of which is checked on its own,
and it may not pass your answer on to the model. Press **Stop** to end the script as well.

When you decline one of the checks that `wait_for` makes while it waits, the wait ends and the
model is told which operation you declined. The checklist then works as in any other turn.

This section does not cover a card that you dismiss or that nobody answers, the cards a tool
shows for its own changes, such as a change to a model or to Crew, or the calls that Claude Code
and Codex make through Biorouter. What was asked does not happen there either, but the model
gets a more general message, and the checklist works as in any other turn.

## What still asks, whatever your mode

A small, fixed set of actions is put to you for approval even in Completely Autonomous. These
are not mode settings and there is no toggle for them — they are the operations where acting
without asking would be irreversible, or would move your data somewhere you cannot see.

| What | What you see | Why it is not left to the mode |
|---|---|---|
| Writing or deleting under a protected system directory, your home directory itself, or a credential store (`~/.ssh`, keychains, browser logins, launchd) | *"Sensitive system operation in Fully-Automatic mode"* | Ordinary file work in Auto stays promptless; these are the writes you cannot undo. Reads are not affected. |
| A shell command that makes SSH trust a server's host key nobody checked: `ssh`, `scp`, `sftp`, `slogin`, `autossh` or `ssh-copy-id` with `StrictHostKeyChecking=accept-new`, `no`, `off` or `false` (in any spelling, in a `-F` config file, or in a `ProxyCommand`); `KnownHostsCommand` set to anything but `none`; `UserKnownHostsFile` or `GlobalKnownHostsFile` set to a file other than the default, such as a file a scan of the server was saved to; the same options given to `sshfs` or its mount helpers `mount.sshfs` and `mount.fuse.sshfs`, and the ssh command `sshfs -o ssh_command=CMD` runs; the same ssh command given to `rsync -e`, `mosh --ssh`, `GIT_SSH_COMMAND`, `RSYNC_RSH` or `core.sshCommand`, with the variable set the POSIX way, in PowerShell (`$env:NAME = value`), in cmd (`set NAME=value`) or with `setx`; a program run in ssh's place (`GIT_SSH`, `scp -S`, `sftp -S`); `ANSIBLE_HOST_KEY_CHECKING` turned off; and `ssh-keygen -R` | *"Sensitive system operation in Fully-Automatic mode"*, then, for example, *"This tool call lets ssh trust a server's host key nobody checked (StrictHostKeyChecking=accept-new, through ssh)."* | A host key is how you know the server is the one you meant. An agent that accepts one for you could hand your password and your data to another machine, and Crew never accepts one by itself. Reading keys (`ssh-keygen -F`, `ssh-keyscan` with no redirect, `cat`) and a plain `ssh` do not ask. This applies in Completely Autonomous mode, where nothing else would ask. |
| Reading a **global** memory category | *"Cross-session memory read"*, naming the category | Global memories are shared by every BioRouter session on the computer, in every project. A session reading one is seeing text another conversation wrote, so you decide each time. |
| Saving or deleting a **global** memory | *"Cross-session memory write"* / *"Cross-session memory change"*, naming the category | Marking a note global is what makes it follow you into every other project. |
| Clearing **all** global memories | *"Deletes every global memory"* | It cannot be undone. |
| Observing or controlling the desktop (Biorouter Copilot) | An approval naming the chat's model, where that model's data is sent, and the computer being controlled | Screenshots, open-window information and application text are sent to the bound model, including anything else visible on screen. The grant covers one user request and all its tool actions, and ends when the reply finishes or you stop it. |

Four related notes on memory:

- **You can read the store yourself.** These approvals name a category; **Settings → Chat →
  Memory** is where you see what is in it, and delete anything you would rather BioRouter did
  not have. See [seeing and deleting what was remembered](../extensions/built-in/memory.md#seeing-and-deleting-what-was-remembered).
- **Project-local memories never prompt.** They live in your project's `.biorouter/memory`, so
  they only reach a session you opened that directory in. Nothing on this page changes them.
- **There is no "read all my global memories" call.** BioRouter refuses it. Global memory is
  read one named category at a time, precisely so each approval names something you can decide
  about — an approval covering the whole store would be a prompt you cannot answer informedly.
  Every global memory is still reachable, one approved category at a time.
- **There is no way round the card, either.** The global store is a directory of text files, so
  the approval would be worth little if the same files could simply be opened. They cannot:
  the file tools refuse any path inside the store and point at the memory tools instead; a
  script running under `execute_code` and the `/agent/call_tool` API are both refused, because
  neither can show you the operation; and BioRouter's memory server started on its own — outside
  the app, for another program — serves project-local memory only. In each case the machine-wide
  store is reached the one way that asks you first.

Two things these approvals are guaranteed against, so that "put to you" means what it says:

- **Nothing can answer them for you.** In particular a `PermissionRequest`
  [hook](../agent-loop/hooks/hooks-reference.md) returning `allow` — the automation you write to
  stop being prompted for routine calls — is ignored on these, and the card is shown anyway. A
  hook can still *deny* anything. The Biorouter Copilot approval goes further: the route that records
  it takes a proof header that only the person at the app can produce, so a model or an ordinary
  API credential holding the daemon's key is refused with *"Only the person using this chat may
  approve Biorouter Copilot."*
- **They never reopen a refusal.** If the same call was already refused — by your own "never
  allow" for that tool, by an administrator's [managed policy](managed-policy.md), or by the
  always-on catastrophic-command block — it stays refused and no card appears. An approval prompt
  is never a second chance at something that was already denied.

An administrator's [managed policy](managed-policy.md) can add further tools to this list.

A write is judged by the path the shell would really write to. A redirect target ends where
the shell ends the word, at an unquoted space, `;`, `|`, `&`, `)`, `<` or `>`, so the
`2>/dev/null` inside `x=$(ls 2>/dev/null)` is the harmless `/dev/null` and does not ask. Quotes,
backslashes and a `$(...)` inside the target keep it whole, so
`> "/tmp/x)/../../etc/passwd"` is still a write to `/etc/passwd`. `>|`, the noclobber override,
is a write like `>`.

## When nobody can be asked

Some runs have no person to answer an approval: `biorouter run` without `-s`, and a scheduled
run. In such a run a call that needs approval is not run, no card is raised, and the model is
told that the call needed a person's approval, that nobody could be asked, that nobody declined
it, and that it should carry on with a call that does not need approval rather than retry the
same one. It is not told that you declined: you were never asked. The run's output shows one
line naming the tool.

What still decides without a person keeps deciding:

- A `PermissionRequest` hook returning `allow` still runs a call a hook may approve. It still
  cannot approve the actions in the table above.
- In a chat a Biorouter agent created, the agent that created it still decides what it may
  decide within its own authority.

A scheduled run in which a call was refused this way is reported as not finished, the same as a
run whose approval expired, so its last-run cursor does not move.

An editor or notebook that hosts Biorouter over ACP does show approval cards. It cannot prove
that a person answered, so an approval that needs that proof is declined at once and the chat
says to use the desktop app. See [approval cards over ACP](../integrations/acp.md#approval-cards).

## File tool scopes

The developer text editor confines writes to the session's working directory,
independently of permission mode. It can also **view** files under Biorouter's
installed skills directory (`<config>/skills`), so a skill can be inspected from
another project. That read scope does not permit edits or links escaping the
skills directory, and secret-file and `.biorouterignore` rules still apply.
The shell has its own permission and sandbox checks; its working directory is
not the text editor's containment policy.

## Scripts: every call is decided on its own

With the [Code Execution capability](../extensions/built-in/code-execution.md) on — the default
— the model reaches most tools by writing a short script (`code_execution__execute_code`) rather
than calling each tool directly. Your mode and your per-tool settings still apply to **every
call the script makes, under that tool's own name**:

- In **Manual Approval** a script's `developer__shell` call gets its own card, naming
  `developer__shell` and showing the command, even when the script itself is on your
  **Always allow** list. **Always allow** or **Never allow** for `developer__shell` applies
  inside a script exactly as it does outside one.
- In **Smart Approval** each call is graded by that tool's own risk annotations, so a read-only
  lookup runs and anything else asks.
- In **Completely Autonomous** the calls run without a card, apart from the operations in the
  table above, which ask in every mode — inside a script too.
- A refused or declined call does not run; the script receives it as an error it can catch.

So an **Always allow** entry for `code_execution__execute_code` means "do not ask me before
running a script" and nothing more — it is not a grant for the tools the script calls. It is
also never a default: the entry exists in your `permission.yaml` only if you added it. See
[the Code Execution guide](../extensions/built-in/code-execution.md#permissions-every-call-a-script-makes-is-decided-on-its-own)
for the full table, including what **Always allow** on a script's card records.

## Where a mode change applies

Each chat keeps its own mode, taken from the saved mode when the chat starts. A change of the
saved mode reaches new chats and unattended work, and a chat that already runs follows it only
when the change is made from inside that chat:

| Where you change it | The chat you are in | Other open chats | New chats | Scheduled runs and background watches |
|---|---|---|---|---|
| Settings > Chat > Approvals | Keeps its mode | Keep their mode | Use the new mode | Use it from their next run or check |
| Asking a chat (the [Settings capability](../extensions/built-in/settings.md)) | From its next tool call | Keep their mode | Use the new mode | Use it from their next run or check |
| `/mode` in `biorouter session` | From its next tool call | Keep their mode | Use the new mode | Use it from their next run or check |

A chat Biorouter loads again later (after a restart, or after it was set aside to make room for
others) starts from the saved mode. Two things read the saved mode directly rather than a
chat's own: a chat on Ollama or the Llama Server sends its model no tools while the saved mode
is Chat only, and the desktop app's file previews admit any non-sensitive path while the saved
mode is Completely Autonomous. Both follow a change at once, in every open chat.

When a chat changes the mode for you, the card it shows names each of these, with how many
scheduled runs and background watches the change reaches. See
[changing settings from a chat](../agent-loop/changing-settings-from-a-chat.md#the-approval-mode).

## Changing the mode in the desktop app

Open **Settings**, choose the **Chat** tab, and pick a mode in **Approvals > Approval mode**.

## Changing the mode in the CLI

To change modes mid-session, use the `/mode` command:

- Autonomous: `/mode auto`
- Smart Approve: `/mode smart_approve`
- Approve: `/mode approve`
- Chat: `/mode chat`

`/mode` changes this session from its next tool call, and saves the mode as the default for
sessions you start afterwards.

To set the default mode, use `biorouter configure`:

1. Run the following command:

   ```bash
   biorouter configure
   ```

2. Select `Biorouter settings` from the menu and press Enter.

   ```text
   ┌ biorouter-configure
   │
   ◆ What would you like to configure?
   │ ○ Configure Providers
   │ ○ Custom Providers
   │ ○ Add Extension
   │ ○ Toggle Extensions
   │ ○ Remove Extension
   │ ● Biorouter settings (Set the mode, tool output, tool permissions, experiments, the workflow GitHub repository and more)
   └
   ```

3. Choose `Biorouter mode` from the menu and press Enter.

   ```text
   ┌   biorouter-configure
   │
   ◇  What would you like to configure?
   │  Biorouter settings
   │
   ◆  What setting would you like to configure?
   │  ● Biorouter mode (Choose how much Biorouter does without asking)
   │  ○ Tool Permission
   │  ○ Tool Output
   │  ○ Max Turns
   │  ○ Default Worker Model
   │  ○ Secret Storage
   │  ○ Toggle Experiment
   │  ○ Workflow GitHub repository
   └
   ```

4. Choose the mode Biorouter should use.

   ```text
   ┌   biorouter-configure
   │
   ◇  What would you like to configure?
   │  Biorouter settings
   │
   ◇  What setting would you like to configure?
   │  Biorouter mode
   │
   ◆  Which mode should Biorouter use?
   │  ● Autonomous (Uses tools and edits files without asking)
   │  ○ Manual
   │  ○ Smart
   │  ○ Chat only
   │
   └  Mode set to Autonomous.
   ```

## Related documentation

- [Managed enterprise policy](managed-policy.md) — the admin-owned tier that overrides every
  mode on this page.
- [CLI command reference](../cli/command-reference.md) — the `/mode` slash command alongside
  the rest of the CLI surface.
- [Configuration file reference](../configuration/config-file-reference.md) — where the
  persisted mode and `permission.yaml` live.
- [Hooks reference](../agent-loop/hooks/hooks-reference.md) — lifecycle hooks, which gate tool
  calls independently of the permission mode.
- [Changing settings from a chat](../agent-loop/changing-settings-from-a-chat.md): asking a chat
  to change the mode, and the card that says what the change reaches.
- [Code Execution capability](../extensions/built-in/code-execution.md) — scripts, and how each
  call inside one is decided.
- [Data privacy and patient data](data-privacy-and-phi.md) — the other decision that matters
  before a session touches sensitive data.
