# BioRouter Crew: native CLI and shared desktop daemon

> **What this is.** How to use `biorouter crew` from a terminal: the shared desktop daemon and its credentials, the per-account remote executable, joining a workspace, naming people, teams and channels, messages, files, agents, chat grants and recovery.
> **Status:** Current. Describes `biorouter crew` on `main` as of 2026-09-27, after that day's CLI fixes (confirmations for destructive commands, connect failures in words, the `watch` starting point and one JSON value per line for streamed commands). It is not a release or end-to-end acceptance claim: the commands are tested against a scripted daemon, and joining by invitation also needs a broker built with the `join-by-name` feature, on by default since 2026-09-25 (see [Join a workspace](#join-a-workspace)). [Revoke access](#revoke-access) and the grant states describe the source as of 2026-09-25 (`dc274655`), after the automatic revocation retry landed. The second round of fixes for the 2026-09-27 live QA (wave 2) changed how names print, what `members add` says, what `members` marks, what reading marks read, the JSON error contract and the retry advice; each changed passage says *Amended by wave 2* and names the QA finding (F10, M11, M18, M20, DW-10, R-3). The third round of 2026-09-28 added `join-invitation --replace`, the terminal refusal of `auth` without a terminal and the steady re-probe of a stopped workspace server; those passages name their T3 finding. On 2026-09-29 the human approval secret was removed: whoever starts the daemon writes a user-action key file that every client reads, so nothing asks for a secret. On 2026-10-16 the [open workspaces and automatic setup](open-workspaces-and-automatic-setup.md) change added `setup`, `doctor`, `host`, `ask`, `defaults`, `connections set-access`, `files list`, the join and delete commands for teams and channels, and `workspace delete`, `governance` and `context`; those passages say *Amended by OW* and name the decision (OW-1 to OW-12). On 2026-10-17 the live finding L8 changed what `join`'s own setup gives a connection never set up from this computer; that passage says *Amended by L8*. In November 2026 the [account ownership](account-ownership.md) change made the server account the person: `join` claims by account with no code against a broker that advertises `account_identity_v1`, `open`, `rejoin`, `profile devices`, `profile revoke-device`, `auth --setup-job` and `grants revoke --reads` were added, `setup` replaces an older copy by default and keeps the workspaces you host current, `host` runs as one setup job, and the host's removal guard applies only against an older broker; those passages say *Amended for account ownership* and name the decision (AO-1 to AO-12). [The command-line manual](../command-line.md) is kept in step with the code and wins where the two disagree.
> **Audience:** People who use Crew from a terminal, and developers and testers of the Crew CLI.

The native CLI and the desktop Crew panel call the same daemon services for connections, membership, transfers, policy and owned tasks, and the same daemon resolves the names both of them accept. Crew is BioRouter's shared workspace for a lab: a small broker process runs under one member's Unix account on a Linux server, and every member reaches it over their own SSH login.

Shared profile IPC currently requires Unix: an authenticated, owner-protected Unix socket connects clients to `biorouterd`. Native Windows shared-daemon attachment is not implemented; there is no TCP fallback for the CLI. The remote Crew broker and bridge currently require Linux. A workspace host must start that broker before anyone connects.

## Start the daemon and choose credential storage

```bash
biorouter crew --help
biorouter crew daemon status
biorouter crew daemon start
biorouter crew credentials status
```

`daemon status` checks the discovered instance. When none is running, including when a crashed daemon left its discovery files behind, it exits 1 with `No Biorouter daemon is running for this profile.` (JSON code `crew_daemon_not_running`). Run `daemon start` only when the daemon is absent: it refuses an already running instance with `A Biorouter daemon is already running for this profile. Stop it first with biorouter crew daemon stop.` Ordinary Crew commands start a missing daemon themselves. Add `--no-start` to require an existing instance. Credential commands require an existing daemon.

The launcher that starts the daemon, the desktop app or the CLI, generates a random user-action key, sends the daemon only its SHA-256 digest on stdin, and saves the key in `<state>/daemon/user-action-key.json` beside `runtime.json` (mode 0600 in a 0700 directory, bound to the daemon's instance ID and pid, written atomically). `<state>` is `$BIOROUTER_PATH_ROOT/state`, else `$XDG_STATE_HOME/biorouter`, else `~/.local/state/biorouter`. Every later client reads the key from that file and sends it as `X-User-Action`. The daemon removes the file when it exits. A daemon whose key file is missing, belongs to another instance or is refused, such as one started by a build that asked for a typed secret, is unusable: a command that may start a daemon stops it by its verified pid and starts a new one, and with `--no-start` it refuses with `crew_daemon_needs_restart`.

The CLI and desktop must use the same BioRouter profile to share an instance. On Unix, the desktop normally discovers or starts this profile daemon and reads the same key file. The desktop also replaces a daemon whose version differs from its own; the CLI does not, so an older `biorouter` on PATH cannot stop a newer app's daemon. Closing the desktop or exiting the CLI leaves the shared daemon running. Explicitly stop it with `biorouter crew daemon stop`; that affects every client attached to the instance. An explicit desktop shared-daemon opt-out or an external backend is a different deployment mode.

In the desktop Crew view, select the same saved connection, sign in when SSH asks for a password or MFA, and pick a team and channel for messages and tasks. Keys and security manages the same keyring or vault backend the CLI uses. Desktop file pickers and CLI file paths both register selections with the daemon's transfer service; switching clients does not create a separate workspace or transfer engine.

There are three separate credentials:

| Credential | Purpose and input |
| --- | --- |
| User-action key | Proves to this daemon that a person is acting through the desktop app or `biorouter crew`. Generated by whoever starts the daemon and kept in `user-action-key.json`; nobody types it. The secret guard refuses a model's casual read of the file. |
| Optional encrypted-vault passphrase | Unlocks this profile's Crew device credentials. The vault accepts 1 to 1024 UTF-8 bytes. The OS keyring is the default credential backend. |
| SSH credentials and MFA responses | Enter only in the native SSH authentication terminal. They are not Crew messages, agent prompts, device codes, enrollment tokens or vault passphrases. |

To use an encrypted vault, initialize it **before preparing identities or saving connections in a fresh Crew profile**. Existing keyring identities are not migrated by this command:

```bash
biorouter crew credentials init
biorouter crew credentials lock
biorouter crew credentials unlock
```

The default secret prompts hide input. At a terminal, `credentials init` asks for the new passphrase twice and sets up no vault when the two differ, since a vault nobody can unlock loses the device keys stored in it. `--passphrase-stdin` reads the vault passphrase for `credentials init` or `credentials unlock` from the first stdin line; a script sends a new passphrase once and is responsible for it. `--approval-key-stdin` is accepted for older scripts: it reads the first stdin line and discards it, and a passphrase then comes from the second line. Without a terminal and without one of these flags, a passphrase prompt is refused with exit status 2. With `send --input -`, `connections save -` or `connections join-invitation -`, the remaining stdin content is the message, the JSON descriptor or the pasted invitation. Supply a passphrase through a trusted pipe; do not put it in command arguments, shell history, environment variables or connection JSON. Native `auth` still requires an interactive terminal. Without one it is the same usage refusal (exit 2, `crew_needs_terminal`), and names `connect` for a server that takes the SSH key alone (T3-CLI-6).

For privacy-sensitive actions, add `--expected-mode private` or `--expected-mode public`, for example `biorouter crew --connection lab --expected-mode private send methods --text 'Hello'`. The daemon refuses a mismatched saved mode instead of changing it. This optional expectation applies to `send`, `tasks start`, `grants grant`, and file upload, download and resume selection; omission preserves existing behavior. It does not change the connection's privacy setting or apply to file cleanup.

## Install the remote executable before connecting

*Amended by OW-9.* `biorouter crew setup` installs it for you, over the SSH session, from the broker the Biorouter build carries (`crew-broker/linux-x86_64/` beside `biorouterd`, or `BIOROUTER_CREW_BROKER_DIR` in development). It checks the size, SHA-256 and `--version` on the server, installs with one rename and keeps the copy it replaced as `biorouter-crew.previous`. It never downgrades, keeps an older copy that runs unless given `--replace-existing`, and replaces a same-version copy whose SHA-256 differs. `setup --server LOGIN` installs for a server with no saved connection; `setup` with a saved connection installs and connects; `doctor` (or `setup --check`) changes nothing. Joining and hosting run the same service, so the manual install below is for a server the service cannot reach.

*Amended for account ownership (AO-8):* `setup` now replaces an older copy by default (`--keep-older` keeps it; `--replace-existing` covers only a copy that does not run or name its version, or a file Biorouter did not put there). `setup --server LOGIN` uses the server target, which makes no device key. Every `setup` and `setup --check` lists the account's workspaces on the server with `biorouter-crew workspaces`, and an install restarts the hosted workspaces still running the older program when nobody else is connected to them (`--restart` restarts them all anyway, `--restart-workspace NAME` restarts the one named anyway and is repeatable, `--no-restart` only reports, `--start NAME` starts a stopped one). A Crew from before account ownership cannot say who is connected, so a workspace on it is restarted only when asked. The `--start` and `--restart-workspace` names are matched to IDs from one listing, rows told apart by workspace ID, host UID and key fingerprint, and an unknown, ambiguous, deleted or (for a restart) stopped name is refused before anything changes. A check names what this computer cannot reach yet in place of a bare `Ready`.

*Amended after the second live run (2026-11):* each setup stage is printed once per command. The listing that `--start`, `--restart-workspace` and `open` run first prints no `Ready` of its own, and the setup after it does not repeat its stages. With `--start` or `--restart-workspace` the restart stage names the workspaces, `Starting acct-lab…`, `Restarting old-lab…` or `Restarting old-lab, then starting acct-lab…`, and keeps `Updating running workspaces…` when none is named. A check that could not list the workspaces prints no `Ready`; its sentence says why, and for a copy too old to list adds the command that updates it when this build carries one setup would install, such as `Crew 1.93.0 in your account on hpc.ucsf.edu is too old to list workspaces. Update it with biorouter crew setup --server alice@hpc.ucsf.edu.`

*Amended by the canonical wording pass (2026-11):* that command repeats the `--port`, `--identity-file` and `--proxy-jump` the setup was given, as `route_flags` prints them, such as `Update it with biorouter crew setup --server alice@hpc.ucsf.edu --port 2222.` A check never says a workspace "wasn't restarted", since it was asked to restart nothing: an outdated workspace it lists reads `old-lab runs Crew 1.94.1, not 1.94.2. To restart it on Crew 1.94.2, run biorouter crew setup --server alice@hpc.ucsf.edu --restart-workspace old-lab; other people may be connected, and their running agent commands stop.`, unless it runs a newer Crew or keeps its state outside `~/.local/share/biorouter-crew`, which keep their own sentences. A run that left a workspace because others were connected keeps `…, so it wasn't restarted.`

*Amended by the chat-parity build (2026-11):* only a run asked to restart that workspace says `…, so it wasn't restarted.` (`--restart`, or its name or ID in `--restart-workspace` or `--start`, which `output::SetupAsked` reads from the request as the desktop's `askedToRestart` does). A plain `setup`, `--no-restart` and a `--restart-workspace` naming another workspace print the look line, with the server's count: `busy-lab runs Crew 1.94.1, not 1.94.2. To restart it on Crew 1.94.2, run biorouter crew setup --server wanjun@leo --restart-workspace busy-lab; 2 other people are connected, and their running agent commands stop.`, `other people may be connected` only for an unknown count, and nothing after the command for none. A workspace with no name is named by its ID, which `--restart-workspace` and `--start` now take too (a name wins over an ID), and one with neither gets the plain update, never `--restart`. Every command the summary suggests repeats the route flags. `profile revoke-device` uses the desktop's words: "Remove", the SSH-first warning, the two questions and `Removed …`. `rejoin` prints `This computer is back in lab. Chats that had Crew access through it need access again.`, and `tasks start` and `ask` on a full-access connection print the task card's access line with the full-access warning in text output. `--show-ids` labels a device ID `Computer ID`.

Every connecting ordinary Unix account on the Linux SSH host needs its own executable at **`~/.local/bin/biorouter-crew`**. The daemon invokes that exact path for `bridge --stdio`; an executable only in `/usr/local/bin` or `/usr/bin`, or available only through `PATH`, does not satisfy this prerequisite. The account hosting the broker needs it too.

Obtain and verify a `biorouter-crew` artifact qualified for the target Linux architecture and runtime. In each connecting account's own SSH session, install the verified file without administrator privileges:

```bash
# Run on the remote Linux host as each connecting ordinary user.
VERIFIED_BINARY='/replace/with/path/to/verified/linux/biorouter-crew'
mkdir -p "$HOME/.local/bin"
install -m 0755 "$VERIFIED_BINARY" "$HOME/.local/bin/biorouter-crew"
"$HOME/.local/bin/biorouter-crew" --version
```

If `connect` fails with code `crew_bridge_missing` (the desktop says Crew isn't set up for your account on the server), this file is missing or not executable. An agent's remote work folder (`remote_root`) may never be, contain or sit inside `~/.local/bin`, `~/bin`, `~/.bashrc.d`, `~/.profile.d`, the folder holding the bridge executable, or the credential and Crew state folders: the bridge refuses remote file and command operations there (`invalid_scope`) and suggests a folder such as `~/crew-work/lab`.

Use qualified local persistent storage and an institution-approved SSH route. Check [Linux artifact portability](linux-portability.md) and [institutional SSH requirements](../../history/biorouter-crew/institutional-ssh-compatibility.md) before deployment; version output alone does not qualify kernel, filesystem, confinement or institution policy. Do not infer compatibility with an older cluster runtime from the current ARM64 test artifact's GLIBC 2.39 requirement.

## Name people, teams, channels and connections

Commands take names. The shared daemon looks each name up in your own view of the workspace (the same `POST /crew/resolve` the desktop uses), so it can only ever find things you could already see. IDs are still accepted everywhere a name is.

| You type | Selects | Matched against |
| --- | --- | --- |
| `@bob` | A person | Active members' usernames on the server, exactly |
| `@bob` with `--former` (`remove-member` only) | Someone who has left the workspace | Former members your view of the workspace still lists |
| `analysis-lab`, `'Analysis Lab'` | A team | Teams you belong to, by name or handle; case, spaces, dashes and dots don't matter |
| `methods`, `'#methods'` | A channel | Your channels in every team; ambiguous when two teams have one |
| `analysis-lab/methods` | A channel in one team | Your channels in that team |
| `--connection lab`, `--connection bob@hpc` | A saved connection | Saved connections, by name (any case) or SSH target |
| A UUID or 64 hex characters | Anything | Always treated as an ID, never looked up as a name; the broker still authorizes it |

- **A person is always `@username`**, the account name on the server. A display name never selects anyone, so a nickname that looks like someone else's cannot redirect a command. A username that differs only in letter case is refused with `Did you mean @bob?`, never corrected silently.
- **Nothing is guessed.** An unknown name prints one line saying so and lists nothing. An ambiguous name lists only candidates you can see and says how to narrow it (for a channel, name its team: `analysis-lab/general`). Either way the command sends nothing and exits with status 1. When several names are wrong, each gets its own line.
- **Person-targeted changes are checked twice.** `invites create`, `members add`, `remove-member`, `ownership offer` and `enroll revoke` send the `@username` you typed along with the ID it resolved to, and the broker refuses the change (`target_mismatch`) if that account is no longer the one you named.
- **Quote a `#`.** In bash, and in zsh with `interactivecomments`, an unquoted `#methods` starts a comment and the command loses its argument. Write `'#methods'` or leave the `#` out: `methods` works everywhere. `@bob` needs no quotes.
- **There is no current team.** A channel name that exists in two of your teams (every team has a `general`) is ambiguous until you qualify it.
- **An older daemon** answers names with `Restart the shared Biorouter daemon to use names; IDs still work.` Restart it, or pass IDs.

Text output names people as `"Bob Lee" (@bob)`, or `@bob` alone when the display name is just the username, and channels as `#methods`; it hides machine IDs. *Amended by wave 2 (F10):* a display name that is not ASCII is also wrapped in Unicode isolates (U+2068 … U+2069) so its direction cannot leak into the line; an ASCII one is printed bare, so a copied `"Bob Lee"` matches that text.

### Scripting with IDs

Scripts can keep passing IDs: UUID-shaped arguments never reach the resolver, so they work against any daemon, including one that predates names. To see IDs, add `--show-ids`, which appends them to text output, or use `--output-format json`, which always carries them. Where they come from:

- A saved connection's ID is `id` in `connections list` and `connections show`.
- `teams create` returns `team.id` and `channel.id`; `channels create` returns `id`; `members --show-ids` lists principal IDs.
- `files upload` and `files download` return a transfer receipt with `id`, and a completed upload carries `blob_id`. Task starts return `run_id`.

Files, transfers, tasks and chat sessions are never looked up by name: `files download` and `send --attachment` take a `blob_id`, `files status|watch|pause|resume|forget` a transfer ID, `tasks show|watch|cancel` a run ID, and `context`, `grants grant` and `grants revoke` a chat session ID. `enroll revoke` given an ID never asks for confirmation, so a script can use it.

```bash
CONNECTION_ID='replace-with-saved-connection-id'
CHANNEL_ID='replace-with-channel-id'
biorouter crew --connection "$CONNECTION_ID" --output-format json history "$CHANNEL_ID" --latest --limit 50
```

## Join a workspace

The host starts the broker once and invites each person by their username on the server. A person joins by pasting the host's invitation, signing in, and sending the host a 16-character code their own computer computed; the host types that code to let them in. Nobody copies a key, a socket path or a numeric user ID.

*Amended for account ownership (AO-1, AO-2, AO-9):* against a broker that advertises `account_identity_v1`, the account is the person. A person joins by pasting the invitation and signing in: `join` claims with `auth.account` as the invited account, and nobody types a code. A member's or the host's new computer needs no invitation at all: `biorouter crew open NAME --server LOGIN` finds the workspace on the server and joins as the account ([Open a workspace from a terminal](../command-line.md#open-a-workspace-from-a-terminal)). The code path below stays for a broker without the capability.

> **Note.** Letting someone in with a code needs a broker built with the `join-by-name` feature; it advertises `join_by_name_v1`. The feature is on by default since 2026-09-25, after its adversarial review and live multi-account runs passed (naming decision D17), so a broker built without feature flags has it. Against a broker built with `--no-default-features`, or one from before the feature, `crew join` says the server can't let people join with a code yet, `enroll invite @bob` is refused, and the host uses the [older enrollment token](#enroll-with-a-token-older-versions) instead. Saving a connection from an invitation works with every broker.

### Host a workspace

*Amended by OW-1, OW-8 and OW-9.* One command does the whole host flow:

```bash
biorouter crew host --name lab --server alice@hpc.ucsf.edu --institution ucsf
```

It prepares the hosting identity, runs a host setup job (probe, sign in if asked, install, start), saves and connects the connection with the work folder the job made and full access, bootstraps, sets the privacy and institution with `policy.set`, sets governance to `open` (a broker without `open_governance_v1` stays managed and says so) and saves the drafted workspace context. *Amended for account ownership (AO-9):* all of it is one setup job with `finish: true`, whose `save`, `join` and `configure` stages run after the start; `configure` runs only when `start` answered `created: true`, so an existing workspace's settings are never changed. `--agent-access off|folder|full` (default `full`) sets the new connection's level. A name the account already hosts on the server is refused before the install with `crew_host_name_in_use`. A failure after the save lists what is left from the job's `steps_left`, with `join` as the join step against an account broker and `workspace bootstrap` against an older one. It asks `Go ahead?` first, and needs `--yes` without a terminal. *Amended after the second live run (2026-11):* with full access the plan it prints before the question ends with the full-access warning and, since the account will host the workspace, the host sentence (`You host lab from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of lab.`), then `Public models never get this access.`; with `--yes` the warning follows the result's agent line instead. A Private workspace without `--institution` is refused with `crew_institution_required` (exit 2). Storage that other accounts can write above the state directory refuses with `crew_host_storage_unsafe` before the start, and `--fix-permissions` lets the job run `chmod go-w` on exactly the folders it named. A failure after the start names what is done and the command that finishes it.

The steps it runs, by hand: prepare this computer's hosting identity, then start the broker on the server as your own account with the public key it printed. `--name` names the workspace: 1 to 40 lowercase letters, digits and dashes. With `--name`, the state directory defaults to `~/.local/share/biorouter-crew/<name>`; `--state-dir PATH` still sets it explicitly.

```bash
biorouter crew connections prepare --show-ids
# Note the public key and the Preparation ID line; only --show-ids prints the ID.

# On the server, as the hosting account:
"$HOME/.local/bin/biorouter-crew" start --name lab --bootstrap-key 'PUBLIC_KEY_HEX'
```

`start` waits for the broker to answer and prints JSON whose `invitation` field is a `brcrew1:` line. Save your own connection from it, naming how you reach the server (an alias from your SSH settings, or `alice@hpc.ucsf.edu`) and the institution for a Private workspace. Then sign in, claim the workspace with the key you prepared, and confirm its institution label:

```bash
biorouter crew connections join-invitation ./lab-start.txt \
  --preparation-id 'PREPARATION_ID' --ssh-target hpc --institution ucsf
biorouter crew --connection lab auth
biorouter crew --connection lab workspace bootstrap
biorouter crew --connection lab privacy set-workspace private --institution ucsf
```

`join-invitation` with `--preparation-id` ends with the two commands that follow it here, `Next: biorouter crew --connection lab auth` and `Then: biorouter crew --connection lab workspace bootstrap`. A joiner's `join-invitation` ends with `auth`, then `join`. The institution label is permanent. Confirm it after `workspace bootstrap` and before any agent task or grant. The [rootless setup checklist](protocol-contract.md#rootless-setup-checklist) lists the broker's lifecycle commands (`status`, `stop`) and what `start` checks.

### Invite someone and let them in (host)

```bash
biorouter crew --connection lab enroll invite @bob
```

The host's broker checks that `bob` is an account on the server, looking up that one name and never listing accounts. The server's own accounts can't be invited: `root`, any account below the server's `UID_MIN` (from `/etc/login.defs`, 1000 when it doesn't say), `nobody`, and any account whose login shell is `nologin` or `false` are refused with `@root is a system account on this server and can't join a workspace.` The command prints `Invited @bob · Bob Lee (name on the server account).` and then the invitation message to send Bob:

```text
Join lab on Crew.
In Biorouter, open Crew, choose Join a workspace, and paste this whole message.
brcrew1:eyJ2IjoxLCJ3b3Jrc3BhY2VfaWQiOiIuLi4ifQ
```

`connections invitation --for @bob` prints the message again. An invitation carries the workspace key, the server's address, and the workspace's privacy mode and institution; it holds no secret, and forwarding it to the wrong person gains them nothing without an account you invited and your approval of their code.

When Bob sends you his code, check who is waiting and let him in. Type the code as he sent it; case, spaces and dashes don't matter:

```bash
biorouter crew --connection lab enroll pending
biorouter crew --connection lab enroll approve @bob 7QK2-M9XA-3JTP-WZ4D
```

- **Saving a code is not letting someone in yet.** `enroll approve` answers `Code saved. @bob joins when their computer confirms the same code.` The broker compares the code only when Bob's computer claims it, so a code you mistyped is caught then, not here.
- **Approve only a code the person sent you themselves.** If `enroll pending` says `A computer trying to join as @bob showed a different code. Check the code @bob sent you; if you typed it wrong, run enroll approve again with --replace. Don't approve a code you didn't get from @bob.`, either you typed Bob's code wrong or something other than Bob's computer tried to join. Compare with the code Bob sent you; never approve one you did not get from him.
- `--replace` replaces a code you already entered. Running `enroll approve` again with a different code and no `--replace` is refused with `You already entered a code for @bob.` and, on the next line, the command that replaces it. `enroll cancel @bob` withdraws the invitation. An invitation expires after 24 hours; inviting again replaces it, and Bob's screen then shows a new status.
- `enroll invite @bob --add-device` invites an existing member to add another computer. *Amended for account ownership (AO-2):* only against a broker without `account_identity_v1`. With it, an invited account is admitted when its `join` claims, with no code, `enroll approve` stays for an older joiner's code, and a member adds a computer with `open`.

### Join (joiner)

Save the host's message to a file, check what it says, save the connection, sign in and join:

```bash
biorouter crew connections join-invitation ./lab-invitation.txt --preview
biorouter crew connections join-invitation ./lab-invitation.txt
biorouter crew --connection lab setup
biorouter crew --connection lab join
```

*Amended by OW-6 and OW-9.* `setup` signs in (asking in the terminal when the server wants a password or a code), installs the broker in the joiner's account when it is missing and connects. On a connection with no work folder yet it also sets full access with a new `~/crew-work/<workspace>` folder, as the desktop's Join does; `--agent-access off|folder|full` names the level instead, and `off` changes nothing. `join` itself runs the same member setup when its connect finds `crew_bridge_missing`, or, with a terminal to sign in at, `crew_ssh_auth_required`, so a fresh account joins in one step. *Amended by L8.* On a connection never set up from this computer (it has never connected, so its `node_id` is null, and no bridge has answered for it, so `server_access` is null) that setup gives agents what `setup` gives, full access where there is no work folder, with the same one warning; the warning names `connections set-access folder` and `set-access off`, since `join` takes no level. On a connection that connected before, it sends no `agent_access`, so a level the person chose, off included, stays (C10). *Amended after the second live run (2026-11):* `setup --agent-access full` and `open --agent-access full` give the same warning, with no sentence about choosing otherwise, and every form of it carries the host sentence when the setup's own listing, or the person's snapshot of a connected connection, says the account hosts the workspace. Once joined, a connection with no work folder ends `join` with `Your agent can't work on lab-ubuntu yet. To let it, run biorouter crew --connection lab connections set-access full.`, or `set-access folder --folder /path/on/the/server` where the server says full access isn't available; JSON output is the join status alone, as before. `auth` still signs in and connects when Crew is already there.

- **The preview is the privacy decision.** It names the workspace, the host and the server, shows the fingerprint and the workspace's privacy (`Workspace privacy: Private · ucsf`), and says how this computer will treat it (`You'll join as Private · ucsf.`). If you choose another institution than the workspace's, it says so (`lab uses ucsf; you chose foreign-lab.`). One computer can't use one server for two institutions, so when another saved connection already reaches the same server under a different institution, the preview warns before you save: `You already use this server for foreign-lab (foreign-synthetic). lab uses ucsf; one computer can't mix institutions on the same server.` Connecting such a connection is refused in the same words. Without `--yes` the command asks `Save this connection? [y/N]` before saving anything. `--mode` and `--institution` change your own choice; `--username` sets your username on the server (default: the one the host invited); `--name` names the connection on this computer (default: the workspace's name). `--ssh-target`, `--port`, `--identity-file` and `--proxy-jump` (empty for none) override the server hints; a relative `--identity-file`, or one starting with `~/`, is made absolute before it is sent, because the daemon takes only absolute paths.
- **Pasting instead of a file:** `connections join-invitation -` reads the message from stdin (end it with Ctrl-D). Because there is then no terminal to ask in, it saves only with `--yes`; check it with `--preview` first.
- **Someone else's invitation:** when this computer's SSH settings sign in to the server as another account than the invitation names, the preview and a `--yes` save say `This invitation is for @bob, but this computer signs in to lab-ubuntu as carol. Ask your host for your own invitation.` A connection saved from it never joins. The next invitation for that workspace is refused until it is run with `--replace`, which saves in place of the never-joined connection the preview offers, and refuses with `crew_nothing_to_replace` (exit 2) when there is none (T3-CLI-4).
- **`crew join` prints your code and waits:** `"Alice Chen" (@alice) invited you to lab.` and `Send Alice this code: 7QK2-M9XA-3JTP-WZ4D`. Your computer computes the code from its own device key and the workspace key in the invitation; nothing the server sends can change it. When Alice approves it, `join` finishes with `You're in lab.` Ctrl-C stops waiting and leaves the invitation open; run `join` again to continue. `--no-wait` prints the current state and returns, for scripts.
- If Alice typed a different code, `join` says `The code @alice entered doesn't match this computer. Send it again: …` with your code. It never prints `Joining lab…` for a code that doesn't match: once Alice saves a code, `join` claims first and then reports what the claim found, and with `--no-wait` it says `Alice saved a code for you, but this computer hasn't joined lab yet. Run biorouter crew join to finish.` when the claim hasn't completed. If you were not invited, it says so and waits for an invitation; an expired invitation ends the command with status 1 and asks you to request a new one. Sign in with `auth` before the first `join`.

An older shared daemon answers these commands with `Restart the shared Biorouter daemon to invite or join with an invitation.`

*Amended for account ownership (AO-9):* against a broker with `account_identity_v1`, the join status comes from `account.status`: `ready` (the account is invited, or is already a member whose device this computer has not added) is claimed at once with `auth.account`, and `join --no-wait` prints `This computer can join lab as your account on the server. Run biorouter crew join to join.`; `removed` ends the command with status 1, `You were removed from lab. Ask a member to invite you again.` and code `crew_join_removed`. No code is printed. `rejoin` gives a saved connection a new device key in place under the same connection ID, staging it as `device-next:{id}` until the broker accepts it, and is the way out of `crew_device_key_missing` and `crew_device_not_recognized`.

### Enroll with a token (older versions)

The enrollment token is the path for a host or joiner on an older version of Biorouter, and for a broker without `join_by_name_v1`. It remains until two releases after joining by invitation ships enabled. Its commands are hidden from `--help` and print a deprecation notice.

1. The joiner saves a connection (from the host's invitation, or from a [descriptor](#save-a-connection-from-a-descriptor)) and sends the host its device public key, `public_key` in `connections show`.
2. The host finds the joiner's numeric user ID (`id -u bob` on the server) and issues a token:
   `biorouter crew --connection lab enroll invite --uid 12345 --public-key 'DEVICE_PUBLIC_KEY_HEX'`. For another device of an existing member, add `--existing-principal PRINCIPAL_ID` (from `members --show-ids`).
3. The host delivers the token through an approved private channel, and the joiner accepts it at the hidden prompt: `biorouter crew --connection lab enroll accept`. `--token-stdin` reads it from stdin (the line after the discarded first line when `--approval-key-stdin` is also given); `--token-fd FD` reads it from an explicit file descriptor.

The authenticated remote account and the enrolled key establish identity in both paths; display names do not change that authority.

### Save a connection from a descriptor

Use a JSON descriptor to script a save, or when the host gave you the workspace details rather than an invitation. `connections prepare` and `enroll prepare` are aliases for the same operation:

```bash
biorouter crew connections prepare --show-ids
biorouter crew connections save ./crew-connection.json
biorouter crew connections list
```

Build `crew-connection.json` from verified workspace information supplied by its host. It is a JSON object with these fields; it contains no device private key or password:

| Field | Value |
| --- | --- |
| `preparation_id` | The `Preparation ID` that `connections prepare --show-ids` prints (JSON output always carries `preparation_id`), to use the device public key already shared for enrollment. Use only when saving a new connection. |
| `name` | A display name. |
| `ssh_target` | Your SSH host alias or `user@host`, using your own remote account. |
| `socket_path` | The broker's verified absolute remote socket path. |
| `owner_uid` | Numeric Unix UID of the remote broker owner; this is not necessarily your own SSH UID. |
| `workspace_id` | The host's verified workspace UUID. |
| `workspace_public_key` | The broker's verified 32-byte public key encoded as 64 hexadecimal characters. This is different from your prepared device public key. |
| `mode` | `private` or `public`; omission defaults to `private`. |
| `institution_id` | Required for private saves, optional for public. Canonical 1 to 64 lowercase ASCII letters, digits, underscores or hyphens, starting with a letter or digit (for example `ucsf`). Omitting `mode` still requires this field because the default is private. |

Optional fields are `port` (number), `identity_file` (absolute local path), `proxy_jump` (SSH jump route), `remote_root` (remote work directory), `remote_execution` (boolean, default `false`) and `cluster_connection_id` (existing cluster connection ID). Unknown fields are rejected. `connections show` includes read-only state, so its entire output is not a valid save or update descriptor. For updates, omit `preparation_id` and supply the complete editable descriptor.

### Sign in and manage saved connections

```bash
biorouter crew --connection lab connections show
biorouter crew --connection lab auth
```

`auth` opens the daemon-owned native SSH terminal for host authentication, passwords and MFA, including admitted `ProxyJump` hops. Wait for the daemon's verified authentication result: it connects the Crew bridge automatically. `connect` can open a bridge using an already available authenticated connection; `disconnect` closes the selected connection and is saved, so it stays closed after a restart of the daemon until `connect` or `auth`. Follow the [SSH hop policy](ssh-hop-policy.md) for known-hosts setup, supported jump syntax and configuration restrictions. SSH transport alone is not a HIPAA compliance determination.

The daemon keeps a connected bridge alive while it is idle and dials it again without a prompt when it drops, and when the daemon starts. It goes on until `disconnect`. After a network failure it tries at once, then after 20 s, 60 s and 180 s, then every 5 minutes, and at once when the computer wakes or its network changes. While the last try found no workspace server running (`crew_broker_not_running`), it tries every 30 s for 10 minutes, then every 5 minutes, so members come back within a few minutes of the host starting it again. A server that closes the connection before the sign-in is tried after 30 s, then 2 and 8 minutes later, then every 10 minutes for 2 hours, then every 30 minutes, so that it does not block the person. The daemon does not dial after `disconnect`, while a sign-in is pending, or after a failure only a person can fix ([When Crew waits for you](../connections-and-troubleshooting.md#when-crew-waits-for-you)). A daemon that was started without a user-action key, as `biorouter serve` starts it, dials nothing by itself. If the workspace no longer knows this computer (its host ran `enroll revoke`), the connection stops for good: `connections list` shows it disconnected with `This computer is no longer a member of lab.`, and JSON output carries `"last_error_code": "crew_membership_ended"` beside `last_error`. Nothing reconnects it by itself; `connect` still may, and checks from scratch.

Connection selection is automatic only when exactly one connection is saved. Otherwise pass `--connection` with the connection's name, SSH target or ID. To replace settings or remove the local saved connection:

```bash
biorouter crew --connection lab connections update ./crew-connection.json
biorouter crew --connection lab disconnect
biorouter crew --connection lab connections remove
```

`connections remove` deletes this computer's device key for the workspace, so it asks for the connection's name to be typed again; without a terminal pass `--confirm lab`. When your snapshot shows that you host the workspace and no other computer of yours is enrolled, it refuses (code `crew_host_controls_would_end`) and names the `enroll invite @you --add-device` command that adds one, because nothing restores the host controls once the last key that holds them is gone. `--give-up-host-controls` removes it anyway. When the snapshot lists another computer enrolled as you, it does not refuse. It says that the host controls continue only if one of those computers still has the workspace saved and lists them by fingerprint and the date each was added, leaving this computer out. That list never shrinks when a computer removes its connection (the broker drops a device only when the whole member is revoked), so it cannot tell whether that computer still holds the workspace. The notice goes to stderr when `--confirm` is given or there is no terminal.

*Amended for account ownership (AO-5, AO-9, AO-10, AO-11):* the refusal and the device list above apply only when the connection's verified `hello` lacks `account_identity_v1`, and the refusal then adds that updating Crew with `biorouter crew setup --server LOGIN` makes the host controls follow the account. With the capability, removing never ends the host controls, `--give-up-host-controls` is accepted and does nothing, and the notice names the `open` command that brings the workspace back from any computer signing in as the account. Every removal says that chats granted through the connection cannot be granted through a new one, and that `rejoin` keeps the connection when only the key was lost. A broker can also drop one device without revoking the member: `profile revoke-device FINGERPRINT` (or `--this-device`) sends `device.revoke` for one of the person's own devices, after saying to take that computer's SSH access away first. `profile devices` lists the person's devices with `added_via` and `this_device`, and `status` names devices added since the person last looked until `profile devices --acknowledge`, which sends exactly the fingerprints that listing showed as new (`status` never acknowledges anything). *Amended after the second live run (2026-11):* on a connection that is not connected, that line names `connect` first (`Connect with biorouter crew --connection lab connect, then check it with biorouter crew --connection lab profile devices.`), because `profile devices` reads the workspace and is refused while disconnected. *Amended by the canonical wording pass (2026-11):* `profile devices` and that line say how each computer was added in the desktop's words, `by signing in to the server`, `when the workspace was created`, `with an invitation token` or `with an invitation`, and nothing for a value they do not know. The line reads as the desktop's notice does, then names the command: `New computer on your account: 3F2A 9C1E 77B0 D4E1, added Nov 6, 2026 by signing in to the server. Check it with biorouter crew --connection lab profile devices.`

## Create teams and channels, and invite members

```bash
biorouter crew --connection lab profile set 'Alex Kim' --avatar 'AK'
biorouter crew --connection lab teams create 'Analysis Lab'
biorouter crew --connection lab teams list
biorouter crew --connection lab channels create methods --team analysis-lab
biorouter crew --connection lab channels list --team analysis-lab
```

Team creation also creates its `general` channel, classified `restricted` in a private workspace or `public_safe` in a public workspace. Explicit `channels create` defaults to `restricted`; `--classification public-safe` requests that separate classification. Avatars accept short text such as initials or emoji. `profile set` sets the display name people see beside your `@username`; it confers no authority.

Names are unique, and the broker enforces it:

- A team name is unique in the workspace. Letter case, spacing, dashes, dots, invisible characters and look-alike letters from other scripts don't make a second name: `Analysis Lab`, `analysis-lab` and `ANALYSIS_LAB` are the same team.
- A channel name is unique in its team, archived channels included, and `general` is reserved. Channel names are lowercase with dashes, so `channels create 'Data Analysis'` saves `#data-analysis` and says so.
- A refused name reads the same whether or not you can see the team or channel that holds it. After ten such refusals in ten minutes the broker answers `Too many name attempts. Try again later.` Everyone in a team can tell whether a name is taken, so keep identifiers out of names.

Rename with `teams rename analysis-lab 'Analysis Group'` (the team's creator), `channels rename analysis-lab/methods protocols` (the channel's owner) or `workspace rename NEW` (the host). A rename keeps the object's ID, so history, invitations and grants are unaffected.

*Amended by OW-1 to OW-5.* In an open workspace (`workspace.governance` is `open`), any member of a team or channel renames, archives and deletes it and adds people to it, `teams join TEAM` and `channels join CHANNEL` join one, and any member runs `enroll invite` and `enroll approve`. `workspace governance open|managed` is the host's switch. `channels delete CHANNEL` and `teams delete TEAM` ask first (`--yes` in a script) and send the name the person confirmed as `expected_name`, so a rename in between refuses with `name_changed`; a team's `#general` goes only with its team. `workspace delete` (host) asks for the workspace's name (`--confirm NAME` in a script), sends the snapshot's stored name, or `null` for a workspace that has none, then removes the connection here. `workspace context show|set FILE|edit|draft [--save]` reads and writes the context document, `set` and `edit` naming the revision they replace so a newer save refuses with `revision_conflict`.

To invite a member of the workspace to a team you created or a channel you own:

```bash
biorouter crew --connection lab invites create @bob --team analysis-lab
biorouter crew --connection lab invites create @bob --channel analysis-lab/methods

# Bob:
biorouter crew --connection lab invites list
biorouter crew --connection lab invites accept analysis-lab
```

A channel invitation's recipient must already belong to the team. `invites accept` needs no argument when you have one pending invitation; otherwise name the team or `team/channel` it is for. Users can belong to multiple teams.

On a broker that advertises `direct_add_v1`, a team's owner (or the workspace host) can add a member of the workspace straight into the team, its `#general` and any channels of it they own, with nothing for the member to accept: they agreed to take part when they joined the workspace.

```bash
biorouter crew --connection lab members add @bob --team analysis-lab --channel '#methods'
biorouter crew --connection lab members add @bob --channel analysis-lab/methods
```

- The first form answers `Added. @bob can now see #general and #methods.` Without `--team`, each `--channel` adds Bob to a channel you own in a team he already belongs to. *Amended by wave 2 (M11):* the answer names the person as every list does and says the team, because every team has a `#general`: `Added "Bob Lee" (@bob) to Analysis Lab. They can now see #general and #methods.`, and without `--team`, `Added "Bob Lee" (@bob) to #methods.`, with the team in front of a channel whose name another of your teams shares (`Analysis Lab / #general`).
- Only a person's own device can do this, never an agent's grant. The broker checks that you own the team (or each channel) or host the workspace, and that `@bob` is still the member you named on this server. With `--team`, the add is one request and every channel must be in that team: one wrong channel refuses the whole add. Without `--team`, each channel is its own request, so the command first checks every channel against your view of the workspace (you own it or host the workspace, it is not archived, Bob is in its team) and adds nothing if one fails. If a later request still fails, the error says which channels were added and where it stopped, and a `--request-id` retry is offered only when the outcome is uncertain. Adding someone who is already there is a success that changes nothing.
- An older broker answers `This workspace's server can't add people directly yet.`; use `invites create` there.

The current channel owner can run `remove-member analysis-lab/methods @bob` (add `--former` for someone who has already left the workspace) or `channels archive analysis-lab/methods`. Both ask first, as the desktop does; without a terminal pass `--yes`. Archiving cannot be undone. Ownership transfers require `ownership offer methods @carol` followed by Carol's `ownership accept methods`. **Acceptance removes the previous owner from that channel.**

The host can remove a person from the whole workspace with `enroll revoke @bob`. It revokes their enrollment, computers and agent grants, which is different from removing someone from one channel, so it asks you to type `@bob` again (`Revoke "Bob Lee" (@bob)? Their membership, computers and agent grants stop working. Type @bob to confirm:`). Where there is no terminal to ask in, pass `--confirm @bob`; `enroll revoke PRINCIPAL_ID` never asks.

These commands name the person the way every list does: `"Bob Lee" (@bob)` when Bob set a display name, and `@crew_frank` alone when the display name is the username, as in `Removed @crew_frank from #methods.`

*Added by wave 2 (M18):* `members` marks `online` the people the broker reports in `online_principal_ids`: their computer is connected to the workspace now, or made a request in the last three minutes. In JSON each person has `is_online`. A broker that predates presence reports no one, and nothing is marked.

## Read, post and follow channel messages

```bash
biorouter crew --connection lab history methods --latest --limit 50
biorouter crew --connection lab send methods --text 'The analysis is ready.'
biorouter crew --connection lab send '#methods' --input ./update.txt
biorouter crew --connection lab search analysis-lab/methods 'analysis' --limit 50
biorouter crew --connection lab watch methods
```

`send` prints `Posted to #methods.` History accepts `--before CURSOR` or `--after CURSOR`, and search accepts `--after CURSOR`. Use the opaque cursors returned by Crew without modifying them. `watch` starts with the channel's newest page (up to 200 messages), as the desktop's channel view does, then follows new messages. `--new-only` starts after the newest message, `--from-start` replays the channel from its oldest message, and `--after CURSOR` starts after a cursor. The daemon polls, checks channel access and streams authorized pages; the CLI renders that shared stream. Ctrl-C detaches the watcher. `channels mark-read methods` marks the channel read up to its newest message; add a cursor to stop earlier. *Added by wave 2 (M20):* reading with `history`, `search` or `watch` never marks a channel read, in the desktop app too, so run `channels mark-read` once you have read it. The command line sends no notifications.

Use `--output-format json` for structured single responses. The streamed commands (`watch`, `join`, `tasks watch`, `files watch`) emit one JSON value per line with either `json` or `stream-json`, their last value and their error included. *Amended by wave 2 (DW-10):* with either JSON format a failed command prints its error object on standard output, where a script reads everything else, and its sentence on standard error. Text output escapes terminal control characters. Content in messages, files and agent output remains untrusted input.

When the daemon ends a watch, text output says why in one sentence, for example `Stopped watching #methods: You no longer have access to this channel.`, or `Stopped watching #methods: This computer isn't a member of this workspace.` when the workspace no longer knows this computer (the words `history` uses for the same refusal). *Amended for account ownership (AO-9):* a watch ended by `crew_device_key_missing` or `crew_device_not_recognized` adds the way back, `Stopped watching #methods: This computer no longer has its key for this workspace. Run biorouter crew rejoin.` In JSON the watch ends on one error value that is both the observer's frame (`type: "error"`, its `code` such as `channel_access_changed` or `scope_changed`, and `clear`) and the command's error (`error`, `request_id`). The code never appears in the text.

## Transfer attachments or share remote references

*Amended on 2026-10-16.* `files list CHANNEL [--limit N]` lists a channel's shared files, newest first, with name, size, who shared it, when and the attachment ID `files download` takes.

```bash
biorouter crew --connection lab --request-id upload-analysis-001 files upload methods ./analysis.txt

TRANSFER_ID='replace-with-transfer-id'
biorouter crew --connection lab files status "$TRANSFER_ID"
biorouter crew --connection lab files watch "$TRANSFER_ID"

# Use blob_id from the completed upload receipt:
BLOB_ID='replace-with-blob-id'
biorouter crew --connection lab send methods --attachment "$BLOB_ID"
biorouter crew --connection lab files download "$BLOB_ID" --output ./downloaded-analysis.txt
```

Uploads and downloads return a transfer receipt before completion; add `--show-ids` or `--output-format json` to see its transfer ID and, once an upload completes, its `blob_id`. Uploading does not automatically post a message; publish the completed `blob_id` with `send --attachment`. Repeat `--attachment` to attach multiple blobs. Add `--overwrite` to download only when you authorize replacing the selected destination. Images and other file types use the same attachment transfer service.

Overwrite approval applies to the file selected at registration. If that file is replaced or changes during the download, publication is refused; a previously absent target cannot be silently replaced. Reselect the destination to approve a changed target when the receipt permits resume. If publication is unconfirmed, inspect the destination first; the daemon will not automatically repeat it.

Choose an existing download destination directory owned by your user and not writable by group or others. The service refuses symlink path components and unsafe destination directories; choose a suitable directory rather than weakening its checks.

`files pending` lists daemon transfer receipts for the selected connection. `files pause TRANSFER_ID` requests a pause; wait until the receipt is inactive before resuming or forgetting it. `files resume TRANSFER_ID PATH` reapproves the upload source or original download destination; retain `--overwrite` when that replacement permission is needed. Ctrl-C on `files watch` leaves the transfer running.

For an incomplete download whose receipt has a `destination_identity`, use `files forget TRANSFER_ID --file ORIGINAL_DESTINATION`. The daemon verifies that selection and removes only its owned partial download before forgetting the receipt; it does not authorize overwriting a published file. For an upload, a completed download or an incomplete download without a destination binding, use `files forget TRANSFER_ID` without `--file`.

A path reference is separate from a transferred attachment:

```bash
biorouter crew --connection lab files reference methods '/project/analysis/results' --label 'Remote results'
biorouter crew --connection lab files show-reference REFERENCE_ID
biorouter crew --connection lab send methods --reference REFERENCE_ID
```

Creating a reference does not upload, download or validate that remote path's contents.

## Run your own agent or grant an existing conversation access

*Amended by OW-6, OW-10, OW-11 and OW-12.* `--provider` and `--model` are optional together: without them a task starts on `CREW_TASK_MODEL` (`defaults set|show|clear`), else `BIOROUTER_PROVIDER` and `BIOROUTER_MODEL`, and with neither it exits 2 with `crew_task_model_required`. `ask CHANNEL TEXT…` is `tasks start` with that model and `--allow-posting`. A task runs at most 60 turns, 200 tool calls and 55 minutes, and in an open workspace on a broker with `wide_runs_v1` may read 99 channels besides its own. What it may do on the server follows the connection's level, which `connections set-access off|folder|full [--folder PATH] [--yes]` sets; `full` asks first. *Amended after the second live run (2026-11):* the question carries the full-access warning, host sentence included on the host's account, and with `--yes` the warning is printed under the result, since nothing was asked.

Choose an already configured provider and model allowed by the workspace and your personal privacy mode:

```bash
PROVIDER_NAME='replace-with-configured-provider'
MODEL_NAME='replace-with-approved-model'
biorouter crew --connection lab --request-id analysis-task-001 tasks start methods \
  --input ./task-prompt.txt --provider "$PROVIDER_NAME" --model "$MODEL_NAME" --allow-posting
biorouter crew --connection lab tasks list

RUN_ID='replace-with-run-id'
biorouter crew --connection lab tasks show "$RUN_ID"
biorouter crew --connection lab tasks watch "$RUN_ID"
biorouter crew --connection lab tasks cancel "$RUN_ID"
```

Before tasks or grants, use `privacy show` to inspect `connection_policy_epoch` and `workspace.policy_epoch`. Optional `--expected-policy-epoch` and `--expected-workspace-policy-epoch` bind the observed epochs only for task starts and grants, for example:

```bash
biorouter crew --connection lab --expected-policy-epoch CONNECTION_EPOCH \
  --expected-workspace-policy-epoch WORKSPACE_EPOCH tasks start methods \
  --input ./task-prompt.txt --provider "$PROVIDER_NAME" --model "$MODEL_NAME" --allow-posting
```

Replace the epoch placeholders with the observed integers. Do not reuse stale values after policy changes. These flags do not apply to sends, transfers or cleanup.

A private model that the workspace's institution has not approved is refused before the task starts, in the desktop's words: `gpt-5.5 is approved for ucsf. foreign-lab uses stanford. Choose a model approved for it, or a local model.` (`--output-format json` keeps the daemon's code, `crew_request_refused`.)

A task that reads a file shared in the channel ends its posted result with a line the daemon adds from what the task actually read, for example ``Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina).`` (several files: `Sources: …`, with `and N more files` past 32). The file name is shown as code, so a name shaped like a link or like the line's own notes stays a name. When two shared files have the same name the agent uses the most recently shared one unless the task names a specific copy; the agent is given the channel's recent files by name, with the newest copy marked, before it reads any. The line tells same-named copies apart: the newest by when it was shared, in the daemon's local time with its offset (``shared by Gina Rossi (@crew_gina) at 2:20 AM UTC-7``, with the day in front when it was not shared the day the result was posted), because a posted line is read long after "newest" stopped being true; an earlier one as `earlier copy`. When the task read only an earlier copy it adds ``A newer copy of `gina-assay.csv` was shared and was not read.`` Two copies shared in the same second are told apart by the order the workspace lists them in. A task that read no shared file ends with `No shared file was read for this result.` instead, so every posted result ends in the daemon's line and a "Source:" line the agent wrote itself is never the last thing in it. Nothing in the agent's reply is removed; a footnote definition in it is shown where it was written, because the channel would otherwise draw it below the daemon's line.

Task starts currently require explicit `--allow-posting` for the destination channel. Repeat `--context-channel analysis-lab/raw-data` to request additional source channels; membership and privacy policy still apply. `tasks list --show-ids` shows run IDs. `tasks watch` follows task status, while channel history contains published activity. Ctrl-C detaches a watcher; cancellation requires `tasks cancel`.

Agents receive task-specific grants and cannot use another user's identity to start or control that user's tasks. Remote file access requires an admitted `remote_root`; remote execution additionally requires `remote_execution: true` in the connection descriptor and an allowed private provider. Agent file paths are relative to that remote work directory. Public-provider grants do not enable these remote file or execution capabilities.

For an existing conversation, open it in the shared daemon and let its current turn finish before granting access. Only a chat saved on this computer can be granted access:

```bash
SESSION_ID='replace-with-conversation-session-id'
biorouter crew --connection lab --expected-policy-epoch CONNECTION_EPOCH \
  --expected-workspace-policy-epoch WORKSPACE_EPOCH grants grant "$SESSION_ID" methods
biorouter crew --connection lab grants list
biorouter crew --connection lab context "$SESSION_ID"
biorouter crew --connection lab grants revoke "$SESSION_ID"
```

`grants grant` also accepts repeated `--context-channel`. The daemon validates the conversation's actual provider and origin; a session ID alone does not authorize access. `grants list` shows each grant's kind (a chat, or one of your tasks), the chat's name and when it expires. `context` returns the authorized context manifest.

A grant belongs to the chat it was made for. A later chat that happens to reuse the same session ID does not inherit it. Deleting a granted chat does not revoke its run: the grant stays in `grants list`, still restricting, until you revoke it.

### Revoke access

`grants revoke SESSION_ID` stops a chat, or one of your tasks, from using Crew. It succeeds only when the workspace confirms it:

| Outcome | What the command prints | Exit status |
| --- | --- | --- |
| Confirmed (HTTP 200) | `Access revoked. Chat SESSION_ID can't use Crew until you grant access again, or start a new chat.` For a task session, also `Its task was stopped.` or its status | 0 |
| Stopped here, not confirmed (503 `crew_revocation_unconfirmed`) | `Stopped on this computer. The workspace hasn't confirmed the revocation yet; Biorouter confirms it with the workspace by itself when the connection is back. biorouter crew grants list shows when it has.` | 1 |
| Refused | The daemon's reason, for example 404 `crew_grant_not_found`, 409 `crew_grant_other_connection` (the grant belongs to another saved connection; pass that one with `--connection`), 409 `crew_grant_replaced` (a new grant is live), 500 `crew_revocation_not_saved` or 403 `crew_user_action_required` | 1 |

After the 503 the grant is already expired and saved on this computer, so this computer's chat can no longer use Crew, but the workspace has not yet confirmed that the run is revoked. The daemon asks the workspace again by itself: at every connect, whether a person's `connect`, a keepalive re-dial or a request that re-dials, and, while connected, at growing intervals until the workspace confirms. No second command is needed, though running `grants revoke` again asks at once. The daemon keeps asking even if the chat is granted access again in the meantime; `grants list` then shows the earlier run under its own heading. `grants list` shows the state: `Stopped on this computer; the workspace hasn't confirmed yet` until then, and `Revoked` afterwards. With `--output-format json`, each grant carries `revocation` (`unconfirmed`, `confirmed` or `ended_by_workspace`) and `remote_revocation_confirmed`. With `--output-format json`, every failure prints `{"error": …, "request_id": …, "code": …}`, where `code` is the daemon's code, such as `crew_revocation_unconfirmed`. *Amended by wave 2 (DW-10):* not every failure. An error has `error` and `request_id`, and usually `code`: the daemon's, or one the command line gives its own errors, such as `unknown_name` and `ambiguous_name` for a name it could not look up (before, those carried no code), `crew_not_sent` for a request that never left this computer and `crew_needs_terminal`. A refusal from the workspace adds `broker_code`.

*Amended for account ownership (AO-12):* `grants list` also lists each chat's permission to read a workspace as the person (`person_reads`), and `grants revoke SESSION_ID --reads` withdraws it with `DELETE /crew/sessions/{session}/reads/{connection}`; none answers `crew_not_found`.

A revoked chat stays restricted for good: its next Crew request is refused with `This chat's Crew access was removed. Start a new chat, or grant access again from Crew.` Revocation invalidates the grant; it is not proof that every already-started remote process has terminated.

A grant can also end at the workspace after access was granted: when the workspace's policy epoch moves (a policy change, or any membership change), when the run's context becomes protected, or when its institution changes. The next Crew request is then refused with `Crew settings changed since access was granted. Grant access again from Crew.`, the grant is stopped on this computer, and `grants list` shows `Ended: Crew settings changed` (`revocation: ended_by_workspace`).

## Use a terminal conversation through the shared daemon

**Bounded runtime qualification:** `5455ebf9` passes the full repository gate, native/Linux builds, deterministic Crew tool use, zero-dispatch revocation and an installed Qwen3:8b history/context/post workflow. The subsequent merge passes typecheck and the full desktop suite. Native continuation recovery below is committed in `532c3b7d`, independently reviewed and covered by 11 shared-conversation and 16 daemon-client tests. The full repository gate, native and Linux non-test builds, and actual terminal leave/abandon/takeover recovery also pass at that checkpoint. Recovery is unavailable in the older `5455ebf9` pair. The [history mapping](../../history/biorouter-crew/evidence/source-only-history-20260922.md) preserves original evidence scopes; these examples are not a full parity claim.

Create a daemon conversation without sending a model prompt, specifying both provider and model after the `session` subcommand (`--create-only` still needs both; an interactive new `--shared-daemon` chat takes the configured pair when it names neither):

```bash
biorouter session --shared-daemon --no-start --create-only \
  --provider "$PROVIDER_NAME" --model "$MODEL_NAME"

# Copy the exact daemon session ID returned above.
SESSION_ID='replace-with-returned-daemon-session-id'
biorouter crew --connection lab --expected-mode private \
  grants grant "$SESSION_ID" methods

# Interactive continuation of that exact daemon conversation:
biorouter session --shared-daemon --no-start --resume --session-id "$SESSION_ID"

# Alternatively, send one prompt to the same daemon conversation:
biorouter run --shared-daemon --no-start --resume --session-id "$SESSION_ID" \
  --text 'Summarize the Crew context that I have authorized for this conversation.'
```

Use the same BioRouter profile throughout, choose an allowed configured provider and model, and finish any active turn before granting access. Creation alone does not grant Crew access. Resume requires the exact session ID; it does not search local sessions. `--no-start` requires an existing daemon. Human approval comes from the user-action key file, which the CLI reads itself; nothing is prompted.

The shared adapter uses daemon agent, reply and session services before constructing any local Agent or project bridge. Without `--shared-daemon`, ordinary `run` remains a standalone local conversation; a daemon-issued Crew grant does not supply its process-local manager with the daemon's live SSH connection. *Amended by the owner's D4 ruling (2026-11-06):* an interactive `session` with no subcommand, and a bare `biorouter`, now uses the shared daemon by itself when one is reachable at a terminal and nothing asks for a local chat, and `--local` keeps it standalone ([Where a terminal chat runs](../command-line.md#where-a-terminal-chat-runs), [account ownership](account-ownership.md#ao-12-a-chat-can-do-what-the-crew-view-does)). A grant's chat still names `--shared-daemon`, as above. A `--no-session` run gets its own session ID namespace, so it can never match a saved chat's grant. Unsupported local-only flags are refused in shared mode. The stream authenticates daemon identity before proof, uses bounded parsing and never automatically resubmits a turn after a transport error.

You can check a hidden local run with `scripts/smoke-crew-standalone.py`. Its
`hidden_cli_no_invocation_v1` contract requires the actual CLI to complete with the fixed
synthetic response and no tool calls, while its process, listener and profile audits hold.
The verdict marks `effective_model_roster` and `forged_call_denial` as `NOT OBSERVABLE`.
You need separate real Rust roster and dispatch test evidence for those claims. You cannot
infer them from model prose, zero calls or the checker's PASS result.
You may see no input echo. Any input echo must be one exact initial user message.
The checker sends the exact prompt to stdin.
You cannot prove which prompt the model received from stream output alone.

Ordinary elicitation questions are answered directly through the Proven-only daemon route for that exact session; a desktop redirect is not required. Unsupported approval types receive an explicit refusal. Durable answer and history persistence is implemented and independently reviewed, but the approval, stream and cancellation acceptance matrix remains pending. An unknown question returns a typed no-write refusal; an answer recorded after its waiter ended reports `recorded_not_delivered`, and a persistence failure is distinct. The CLI treats only typed `unknown` as a no-op and never automatically resubmits an answer.

If the exact session has a pending Stop-and-Send continuation, interactive resume
offers `takeover`, `abandon`, or `leave`. Takeover revokes the previous client's
continuation claim; abandonment discards the claim. Neither recovers another
client's unsent draft. Noninteractive commands leave pending claims unchanged.
A settling or changed generation requires another explicit inspection. The next
deliberately submitted turn uses the acquired lease; leaving before submission
releases only that known unused lease. An uncertain submission is never
automatically replayed or abandoned. These choices use the daemon's existing
human-approval and exact-generation checks.

## Privacy, retries and recovery

```bash
biorouter crew --connection lab privacy show
biorouter crew --connection lab privacy set-personal private
# Workspace host only:
biorouter crew --connection lab privacy set-workspace private
```

`set-personal public` and `set-workspace public` ask for the workspace's name to be typed first, as the desktop's typed confirmation does; without a terminal pass `--confirm lab`. Going private asks nothing.

The accepted mode values are `private` and `public`. Workspace policy, personal mode, channel classification, provider policy and grants jointly restrict operations. A public setting or a `public-safe` channel does not override another restriction or automatically declassify private content. Connection and policy changes invalidate relevant grants and can require reconnection and renewed authorization. Each connection remains a separate workspace scope; cross-channel context is explicitly granted.

For retryable broker mutations, task starts and transfer starts, retain the same `--request-id` and the same operation after an uncertain response. The ID must be 1 to 128 ASCII letters, digits, underscores or hyphens. `tasks cancel` sends no request ID; running it again is its retry. Without an explicit ID the CLI generates one. When a mutation was sent and its outcome is unknown (no answer, or a server error), the error ends with a retry hint naming that ID; JSON output always carries `request_id`. *Amended by wave 2 (R-3):* the daemon now says which it was. A bridge lost after the request was written is `crew_outcome_unknown` (`Crew couldn't confirm whether this reached lab. Check the channel, then retry with the same request ID.`), and gets the retry hint; before, it arrived as a plain `400` refusal, so the hint was dropped for a post the workspace had in fact applied. A request that never left, `crew_not_sent` or `crew_reconnecting`, is a definite answer: nothing changed, run it again as it was, and no hint is printed. A workspace server whose disk failed while saving says the change `may not have been saved` and gets the hint too.

A refusal from the workspace is printed as a sentence, never with the broker's code in front of it: `Only the team's owner or the workspace host can add people to it.`, not `forbidden: Only the team's owner…`, and `This computer isn't a member of this workspace.` for a device the workspace no longer knows. The code stays in JSON output as `broker_code`, beside the daemon's `code`, for scripts and for support. A different intended operation needs a different ID. This is not a blanket transaction mechanism for every command.

Transfer retries reapprove the selected local file and compare the saved operation and file identity. An exact accepted replay returns the existing receipt without launching a second transfer; changed selection, content identity, scope or overwrite authority can be refused. Resume an interrupted transfer using `files resume`, rather than expecting a start replay to resume it.

For recovery, inspect `daemon status`; if the daemon is absent, run `daemon start` first. Unlock an encrypted vault if used, authenticate the connection, then inspect `files pending`, `tasks list` and `grants list`. Do not assume tasks or transfers automatically resumed after a restart. If a task reports interrupted setup, an unknown durable outcome or unconfirmed cancellation, inspect its conversation or channel and retry cancellation or revoke the grant as indicated before deliberately starting another task. A cancellation the daemon was still waiting on when it stopped reads as unconfirmed after the restart, and the daemon confirms it by itself at the next connect. A successful local cancellation request alone does not confirm remote process termination.

If daemon identity verification, workspace key verification or SSH policy preflight fails, resolve that reported mismatch before reconnecting. Do not replace trusted descriptors, keys or runtime files merely to suppress the refusal. An existing daemon whose user-action key is missing or refused is stopped and replaced by the next launcher that may start one, after it checks that the pid is this profile's `biorouterd`.

Implementation references: [CLI arguments](../../../crates/biorouter-cli/src/commands/crew/args.rs), [command routing](../../../crates/biorouter-cli/src/commands/crew/mod.rs), [native daemon client](../../../crates/biorouter-cli/src/daemon_client.rs), [name resolver](../../../crates/biorouter-server/src/routes/crew/names.rs), [invitation and join routes](../../../crates/biorouter-server/src/routes/crew_authentication.rs), [connection schema](../../../crates/biorouter/src/crew/mod.rs), [profile and grant routes](../../../crates/biorouter-server/src/routes/crew_profile.rs), [desktop daemon attachment](../../../ui/desktop/src/biorouterd.ts).

### Synthetic development QA input (bounded launch qualification)

The Electron development shell's `--dev-approval-key-stdin` path is removed. The desktop app reads the user-action key file itself, so a test driver sends no approval input. SSH and MFA answers are still never automated.

The current acceptance fixture uses the user-selected existing private `versa_azure` provider with model `gpt-5.5-2026-04-24`. This is a fixture choice, not a new default or a relaxation of Crew provider policy. Earlier Qwen results retain their original scope.

### Institution binding (required work in progress)

New private SSH connection saves require a canonical institution ID in current source. A shared host receives an explicit initial label that cannot change through a privacy toggle; unlabelled legacy hosts allow human collaboration only until labelled. Local providers may serve any institution; institutional providers must match the host’s institution. Grants and retained session data must preserve that binding through connection/workspace epochs and provider changes. The host confirms its immutable shared label with `privacy set-workspace private --institution ucsf` after `workspace bootstrap` and before tasks/grants. Public/private toggles do not erase that label. Source checks and native build pass; live qualification remains incomplete.

Crew-scoped copy, diverge and edit-diverge are refused before a child is created, including scopes retained after revocation or expiry. Start a fresh conversation and explicitly grant Crew context. Ordinary conversation derivation retains the union of institution owners. This source-reviewed restriction is intentional; institution runtime validation remains pending.

## Related documentation

- [Naming design](naming-design.md): the selector grammar, the resolver's rules and why joining uses an invitation and a device code.
- [Broker protocol](protocol-contract.md): the wire methods these commands call, and the rootless setup checklist.
- [UI redesign specification](ui-redesign-spec.md): the desktop screens that do the same things, including the four places to revoke access.
- [SSH hop policy](ssh-hop-policy.md): host-key trust and jump-host rules for `auth` and `connect`.
- [Implementation status](../../history/biorouter-crew/implementation-status.md): which of these commands have live evidence, and at which revision.
- [Implementation plan](../../history/biorouter-crew/implementation-plan.md): §15 CLI and GUI parity and §16 naming requirements.
- [Crew command line](../command-line.md): the user manual for these commands.
