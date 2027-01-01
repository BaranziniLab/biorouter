# biorouter CLI command reference

> **What this is.** The reference for every `biorouter` command-line subcommand and its flags, plus the slash commands, themes, and keyboard shortcuts available inside an interactive session.
> **Status:** Current.
> **Audience:** end users

biorouter ships a command-line interface (CLI) for managing sessions, configuration, and extensions, and for running tasks headlessly. This page lists the commands you can run from your shell, then the controls available once you are inside an interactive session. For the manual verification script that exercises this same surface, see the [CLI QA checklist](qa-checklist.md).

## Contents

- [Flag naming conventions](#flag-naming-conventions)
- [Core commands](#core-commands)
- [Session management](#session-management)
- [Task execution](#task-execution)
- [Extensions, skills, and knowledge](#extensions-skills-and-knowledge)
- [Project management](#project-management)
- [Interface](#interface)
- [Terminal integration](#terminal-integration)
- [Interactive session features](#interactive-session-features)
- [Navigation and controls](#navigation-and-controls)

## Flag naming conventions

The biorouter CLI follows consistent patterns for flag naming to make commands intuitive and predictable:

- **`--session-id`**: Used for session identifiers (e.g., `20251108_1`)
- **`--schedule-id`**: Used for schedule job identifiers (e.g., `daily-report`)
- **`-n, --name`**: Used for human-readable names
- **`--path`**: Used for file paths (legacy support)
- **`-o, --output`**: Used for output file paths
- **`-r, --resume` or `-r, --regex`**: Context-dependent (resume for sessions, regex for filters)
- **`-v, --verbose`**: Used for verbose output
- **`-l, --limit`**: Used for limiting result counts
- **`-f, --format`**: Used for specifying output formats
- **`-w, --working_dir`**: Used for working directory filters

## Core commands

### help

Display the help menu.

**Usage:**

```bash
biorouter --help
```

### configure

Configure biorouter settings - providers, extensions, etc.

**Usage:**

```bash
biorouter configure
```

`configure` is interactive and needs a terminal. Run from a script, a pipe or
anywhere else without one, it changes nothing and exits with status `2`, naming
the non-interactive route instead: choose the model with
`biorouter models set --provider <provider> --model <model>` and pass the
provider's API key in its environment variable (for example `OPENAI_API_KEY`),
or save it with `--secret-stdin` below.

**Entering a provider's key without echo:**

```bash
biorouter configure --provider <provider> --secret-stdin
```

Saves that provider's API key and nothing else, so a key is never typed at the shell's own prompt,
put on a command line or kept in shell history. At a terminal it asks for each required key at a
hidden prompt. Otherwise it reads `NAME=value` lines from stdin, for example from a file only your
account can read (`< keys.env`); blank lines and lines starting with `#` are skipped, and at most
64 KiB is read. It takes only the provider's secret settings: a setting that decides where a key is
sent, such as an endpoint, is set with `biorouter configure`. A refused line is named by its number
and never repeated. The key is checked with the provider before anything is written (a provider
with no way to check a key until it is used is only set up with it), and a rejected, unreachable
or slow provider (30 seconds) leaves the saved settings as they were. The
provider and model choice does not change. Run it as the account that runs `biorouter serve`, and
restart `serve` so it reads the new key. In an agent's shell (`BIOROUTER_TERMINAL` set) it refuses
with status `2`, because a key typed for an agent would pass through its model. The two options
are used together; either alone is a usage error.

The provider list, and the provider list of the default worker model, leave out the two
decision-model providers (`ollama_decision`, `baseten_decision`), as the desktop's provider
catalog does. A decision model answers typed questions and writes no reply, so the setup's test
request could never succeed, and a decision model cannot carry out a subagent's task.

`biorouter configure`, then Configure Settings, then **Default Worker Model**, chooses the model
subagents run on when the agent names none, or **Same as the chat's model** to clear it. It writes
`BIOROUTER_WORKER_PROVIDER` and `BIOROUTER_WORKER_MODEL` in one config write; see
[Model control](../agent-loop/subagents.md#model-control). It replaced the Lead/Worker Model
setting, and the command line tool carries an old lead/worker setup across the first time it
starts on this version.

To make a decision model a chat's model, use
`biorouter models set --provider ollama_decision --model tev1:0.8b`, or `--provider` and
`--model` for one session or run; see [Decision models](../agent-loop/decision-models.md#a-decision-model-as-the-chats-own-model).
Their keys are their chat siblings' (`OLLAMA_HOST`, `BASETEN_API_KEY`), which configuring Ollama
or Baseten saves.

### info [options]

Shows biorouter information, including the version, configuration file location, session storage, and logs.

**Options:**

- **`-v, --verbose`**: Show detailed configuration settings, including environment variables and enabled extensions

**Usage:**

```bash
biorouter info
```

### models

Inspect and update model/provider configuration from the CLI.

**Usage:**

```bash
# Show the configured provider and model
biorouter models current

# List available providers
biorouter models providers

# List known models for a provider
biorouter models list openai
biorouter models list ollama --format json

# Set the default provider and model
biorouter models set --provider openai --model gpt-6-sol

# Local models for Llama Server: the catalog, what is downloaded, and from where
biorouter models local list
biorouter models local list --format json

# Download a model ahead of time, then stop the server again
biorouter models local pull qwen3.8-27b

# Delete a downloaded model's Hugging Face files
biorouter models local rm gemma4-31b

# The decision models this machine can use, local first
biorouter models decision list
biorouter models decision list --format json

# Install a decision model into the Ollama on this computer (tev1:0.8b by default)
biorouter models decision pull
biorouter models decision pull clef-flash:latest

# Every chat, decision and speech model: set up or not, where its key goes, last check
biorouter models status
biorouter models status --format json

# Check that models answer (every set-up model when none is named)
biorouter models check
biorouter models check chat/openai agent/claude_code
biorouter models check --yes chat/anthropic

# Set up a provider: its key at a hidden prompt, then the check
biorouter models setup openai
```

### Provider profiles

Use a `provider@alias` wherever Biorouter takes a provider name. These commands create two
Versa account profiles and choose one as the terminal or desktop default.

```bash
biorouter models profile set versa_azure@research
biorouter models profile set versa_azure@lab
biorouter models profile list
biorouter models list versa_azure@lab
biorouter models set --provider versa_azure@lab --model gpt-5.6-sol-2026-07-09
```

The terminal setup prompts conceal API keys. For deployment scripts, `models profile set
<provider@alias> --stdin` reads a JSON object of provider configuration keys and string values.
Credential fields are written to the configured credential store. Save profiles for the OS user
and Biorouter configuration root the daemon runs under. The desktop and served settings use
the same profile store, and the model picker shows profiles by their aliases.

`models profile set` asks what the desktop's account dialog asks, from the same list of setup
fields: the fields above the fold first, then the Advanced ones only if you choose to change them.
It never asks for a field the first setup keeps out of the form, such as Versa API Azure's
deployment name. A value equal to the provider's own default is not saved, so the account keeps
following that default. `biorouter configure` places a provider's fields the same way: a
required field that has a default is saved with it and offered among the optional settings.

An AWS Bedrock account takes an AWS profile name and a region, like the first setup, or a Bedrock
API key. The account signs only with that profile's own credentials, and refuses a profile whose
`credential_source` is this computer's environment, container or instance identity.

Update an existing alias to rotate a credential for that account. Give another account its own
alias so both remain selectable and each chat keeps its account choice.

Claude Code and Codex use their vendor sign-in in a profile-specific account directory.

```bash
biorouter models profile set claude_code@work
biorouter models profile login claude_code@work
biorouter models profile exec claude_code@work

biorouter models profile set codex@personal
biorouter models profile login codex@personal
biorouter models profile exec codex@personal -- --help
```

Give an account a name to tell it apart in model pickers and in the chat ("Claude Code (Lab)",
"Claude Opus 5.5 · Lab"). A new account can be created by its name alone: its alias is derived
once from the name. `rename` changes only the name, so the alias, the account's chats and the
default, worker and Crew task models that use it stay as they are. Naming a provider without an
alias names its main account.

```bash
biorouter models profile set claude_code --name "Wet Lab"   # creates claude_code@wet-lab
biorouter models profile set openai@work --name Work        # saves the account, then names it
biorouter models profile rename claude_code@wet-lab "Lab 2"
biorouter models profile rename claude_code Home            # names the main account
```

A name is 1 to 40 letters, digits, spaces, dots, hyphens or underscores, and is unique per
provider with case folded: "You already have a Claude Code account named Lab." `list` shows each
account's name beside its alias.

Use `biorouter models profile remove <provider@alias>` to remove a profile. Removal is refused
while the account is the default, worker or Crew task model; choose a different one first. A Claude
Code or Codex account is signed out first, then its folder goes too; if the sign-out cannot finish,
`remove <provider@alias> --anyway` removes it without signing out. If a
chat needs a removed profile, choose an account for the chat before continuing. Local model
providers such as Ollama and Llama Server are selected by their provider and model names.

`logout <provider@alias>` signs a Claude Code or Codex account out with the vendor's own command,
after checking that the CLI uses the account's folder. `logout` and `remove` refuse a bare
`claude_code` or `codex`: the main account is yours to sign out. `list` shows each Claude Code and
Codex account's sign-in state; the full address shows only at your own terminal.

`set`, `rename`, `logout` and `remove` refuse to run in a chat's shell: change accounts yourself in
a terminal on this computer. See [Several accounts](../providers/several-accounts.md).

`models local` works on the shared model store directly, so it needs no running app or daemon.
`local list` labels each downloaded model with the copy Llama Server would start from: the
Hugging Face cache first, then a GGUF pulled into Ollama. `local pull` resolves a name the way a
chat does, so a name from an earlier catalog (such as `gemma4` or `qwen3.5-4b`) downloads the
model it now runs, `qwen3.8-27b`, and says so; when the retired model's own Hugging Face
download is still on disk, it also says how to free it. `local rm` resolves a name exactly, so
`local rm gemma4` deletes the files that retired model left behind and never the default
model's. A model pulled through Ollama is removed with `ollama rm`. See the
[Llama Server model catalog](../providers/llama-server/model-catalog.md).

`models decision list` lists the decision models available now: the ones pulled into the local
Ollama that declare the decision capability, and Baseten's when a Baseten API key is saved. Each
line names the model as `provider/model` (a spelling `--model` takes everywhere; a bare name such as `tev1:0.8b` or `joey-1` works too), with
Baseten's by their aliases (`baseten_decision/joey-1`, `elephant-1`, `mammoth-1`), its privacy
tier and where it runs (`this computer`, `Baseten`, or `Ollama` or `Ollama cloud` for an Ollama
model that is not on this computer; a `-cloud` or `:cloud` tag reads `Ollama cloud` even on a
loopback `OLLAMA_HOST`), its context window in tokens (16,000 for Baseten's three, 2,048 for
`tev1:0.8b`, 16,384 for `clef-flash:latest`), the question kinds it
answers (yes/no, choice, score) and the adapter that reads its probabilities. The list is in the
order the automatic choice tries it: local models first, with the shipped default `tev1:0.8b`
first among the Ollama models and the rest by name, then Baseten's smallest first. A copy Ollama
cannot load (one in a format it no longer supports) is listed after the other Ollama models and
before Baseten's, marked `cannot be loaded`, with a line under it naming the fix
(`ollama pull <model>` or `ollama rm <model>`); the automatic choice skips it. With
`--format json` that sentence is the entry's `loadRefusal`, present only when it is set, and a
Baseten entry keeps Baseten's slug in `model` (`decision-models/baseten-joey-2b-latest`) with
the alias in `displayName`. Last, and also when no model is available, it names each local Clef
model that is not installed with the `biorouter models decision pull` command that installs it.
See [`decide`](#decide-options) and [Decision models](../agent-loop/decision-models.md).

`models status` lists every chat provider, coding agent, decision model and speech model with
its id, whether it is set up (and which keys it still needs), the address its key goes to, and
its last check. `models check [TARGET...]` sends a short request to each target named, by an id
from `models status` or a provider name such as `openai`, or to every model that is set up when
none is named, and prints each step as it lands, then one line per target with the fix for any
failure. It prints where each key goes first, and asks y/N before sending when a target's address
is not its provider's default or it sends another provider's key, unless `--yes`. It exits 1
when any check failed. Both run in the terminal's own process, so no daemon is needed, and the
desktop's Models page shows the same results. See [Model setup](../providers/model-setup.md).

`models setup <PROVIDER>` asks for the provider's key at a hidden prompt, the same entry as
`configure --provider <PROVIDER> --secret-stdin`, saves it once the provider accepts it, then runs
`models check <PROVIDER>`. A chat in the terminal names this command when you ask it to set up a
provider, because its Model setup tools only read there and a key is never typed into a chat
([Model setup](../extensions/built-in/models.md)).

`models decision pull [MODEL]` installs a decision model into the Ollama that `OLLAMA_HOST` names,
which must run on this computer, and checks that Ollama answers decisions with it: a decision
model on this computer is the only kind that may read a private chat. It offers `tev1:0.8b` (the
default, about 1.5 GB) and `clef-flash:latest` (about 12 GB; `clef-flash` is accepted). No daemon
is needed, and the next model listing sees the model. Before anything is printed it refuses what
`POST /decisions/models/install` refuses: a model it does not offer, an `OLLAMA_HOST` that does not
resolve, an Ollama on another computer (nothing is sent to it) and an Ollama that is not running.
On a terminal it shows a spinner with "Downloading tev1:0.8b… 412 MB of 1.5 GB". Off one it prints
to stderr "Downloading tev1:0.8b from Ollama's library…", each of Ollama's steps once, then
"Downloaded 1.5 GB. Checking that Ollama answers decisions with tev1:0.8b…", and on stdout
"Installed tev1:0.8b: Private, runs on this computer. Private chats can now use it for monitors
and decisions." A failure exits non-zero and quotes Ollama's own words. Two minutes with no bytes
from Ollama stops the download, and running the command again resumes it. See
[Installing a local decision model](../agent-loop/decision-models.md#installing-a-local-decision-model).

### version

Check the current biorouter version you have installed.

**Usage:**

```bash
biorouter --version
```

### doctor [options]

Check system prerequisites and the CLI install. It prints one status line per prerequisite (Git, uv, Python 3, Node.js, AWS CLI, `llama-server`, the Rust toolchain), says whether `biorouter` is on your PATH, and reports the local model sidecar. Its **Dictation** section prints the lines of `biorouter dictation status`, and `--format json` carries the same object as `dictation`; it never starts a dictation worker, and lists microphones without opening one. Run it first when an extension will not start or a package runner is missing.

**Options:**

- **`--format <FORMAT>`**: `text` (default) or `json`
- **`--no-update`**: Skip the networked self-update check
- **`--fix [<DEPENDENCY>]`**: Hand a failing prerequisite to Biorouter. This opens a session briefed with the dependency, this machine's environment and what to verify. Pass a name (`--fix uv`), or leave it bare to take the first missing required one

**Usage:**

```bash
biorouter doctor
biorouter doctor --fix uv
biorouter doctor --format json --no-update
```

### dictation

Local dictation: the speech engine built into `biorouter` and `biorouterd`, and the speech models it runs. No model comes with an install or an update; you install one with `dictation install`, from the Baranzini Lab's releases on GitHub, into your own data folder (`~/.local/share/biorouter/dictation/models/` on macOS and Linux, `%LOCALAPPDATA%\UCSF\biorouter\data\dictation\models\` on Windows, `<root>/data/dictation/models/` under `BIOROUTER_PATH_ROOT`). Every file is checked against a SHA-256 pin compiled into Biorouter. The commands work offline on the files they find, need no running app or daemon, and print every sentence from the message catalog in [dictation surfaces](../dictation/surfaces.md#message-catalog). Design: [engine and models](../dictation/engine-and-models.md).

A refusal that means nothing was attempted exits `2` with its sentence alone: an agent's shell (`BIOROUTER_TERMINAL` set), no terminal without `--yes`, `--system` without root or Administrator, your organization's managed policy, an unknown model id, a build with no engine, or a processor that cannot run it. A failed download, hash or verification exits `1`.

#### dictation status [options]

Show whether this computer can dictate with Biorouter's local engine, and why: whether this build carries the engine, whether the processor can run it (with the sentence that says what it lacks), the backend and thread count, the worker's state and memory, the installed speech models and where they are, the model folder and account, what your organization's managed policy allows, and the terminal's microphone (`Microphone:`; in `--format json`, `capture` with `available`, `reason`, `backend` and the number of `devices`). The microphone line comes from listing the input devices without opening one, so no permission prompt appears; `reason` is `no_audio_system` where no PulseAudio, PipeWire or ALSA device answers (a server, a container; an ALSA device that routes to PipeWire or PulseAudio counts only while that server is running), `no_device` where the audio system has no input, `policy` when your organization turned live dictation off, and `not_compiled` in a build without it. Reading the status never starts a dictation worker. It always exits 0. `biorouter doctor` prints the same lines in its **Dictation** section.

**Options:**

- **`--format <FORMAT>`**: `text` (default) or `json`, a versioned object (`"schema": 1`) for scripts; later versions only add keys
- **`-v, --verbose`**: Also start a worker only to read its first message (its protocol, engine build and CPU features) and stop it again, or show why it could not start, with the last lines it wrote to stderr. Under a managed policy that turns dictation off, nothing is started and the policy's sentence is shown instead

**Usage:**

```bash
biorouter dictation status
biorouter dictation status --format json --verbose
```

#### dictation list [options]

List every speech model in the catalog with its size, languages and how well it suits this computer, whether it is installed and in which folder, which one is in use, and any retired or unrecognized file found in a model folder. Alias: `ls`.

**Options:**

- **`--format <FORMAT>`**: `text` (default) or `json`

#### dictation install [options] [MODEL]

Download a speech model and the voice detector it needs, check each file against its pin, and place them in your data folder. With no `MODEL` it installs the one recommended for this computer: `whisper-large-v3-turbo-q5_0` (574 MB) on Apple Silicon, `whisper-small.en-q8_0` (264 MB) elsewhere, each with `silero-vad-v6.2.0` (885 KB). It shows each file's size and SHA-256, the source and the target folder with its account, then asks once at a terminal. A download that stops (Ctrl-C, a lost connection, a killed process) keeps its partial file, and the next `install` resumes from it. On Apple Silicon it then prepares the model in the background (one load and a short decode, so the first dictation does not wait for Metal's shaders to compile) and returns without waiting. Alias: `pull`.

**Options:**

- **`--from <FILE|DIR>`**: Install files you already downloaded, for example on a computer with no network. Each file is identified by its SHA-256, whatever its name; `biorouter dictation urls` lists what to download
- **`--system`**: Install into the computer's shared folder, which every account reads (`/var/lib/biorouter/dictation/models` on Linux, `/Library/Application Support/Biorouter/dictation/models` on macOS, `%ProgramData%\Biorouter\dictation\models` on Windows). Needs root or Administrator, and refuses a path whose folders other accounts could change or that passes through a link. Nothing is prepared in the background, because each account's Metal cache is its own
- **`-y, --yes`**: Install without asking. Needed without a terminal

It is always refused in an agent's shell: a person installs speech models, from their own terminal. On Linux, when a `biorouterd` on this computer runs as another account (the packaged `biorouter` service user), `install` and `status` say that models you install are not visible to it and print the `sudo -u <service user> -H biorouter dictation install` line to run instead.

**Usage:**

```bash
biorouter dictation install
biorouter dictation install --yes whisper-small.en-q8_0
biorouter dictation install --from ~/Downloads/
sudo biorouter dictation install --system
```

#### dictation remove [options] `<MODEL>`

Remove an installed speech model from your folder (or the shared one with `--system`). Removing the last speech model there removes the voice detector too; the detector stays while another speech model in that folder needs it or is being installed. It refuses while another Biorouter process installs the same model, asks at a terminal, and is never refused by managed policy. Alias: `rm`.

**Options:**

- **`--system`**: Remove the copy in the computer's shared folder (needs root or Administrator)
- **`-y, --yes`**: Remove without asking. Needed without a terminal

#### dictation use `<MODEL>`

Choose the speech model dictation uses; it is saved as `BIOROUTER_DICTATION_MODEL` in your configuration. It refuses a model that is not installed, one your organization's policy leaves out, and an English only model while the dictation language is not English. Refused in an agent's shell.

#### dictation urls [MODEL]

Print the download address, size and SHA-256 of a model's files and of the voice detector it needs (with no `MODEL`, the one recommended for this computer), for a computer that cannot reach GitHub: download them elsewhere, copy them over, then run `biorouter dictation install --from <file|dir>`.

**Usage:**

```bash
biorouter dictation urls whisper-small.en-q8_0
```

#### dictation verify

Hash every installed model file in every folder again and compare it with its pin. A file in your own folder that does not match is deleted; one in another folder is reported. Exits 1 when any file failed.

#### dictation bench [options]

Measure how fast this computer transcribes 5.5 s of the bundled sample with the model in use, and record the real time factor, which decides whether a slow model is offered as suitable here.

**Options:**

- **`--format <FORMAT>`**: `text` (default) or `json`

#### dictation devices [options]

List the microphones `biorouter dictate` can use, with the system default marked, without opening any of them, so no permission prompt appears. Where there are none it says why, in the words `dictate` would use: over SSH it gives the routes that work from your laptop, in a container or a WSL without WSLg it says so, and on a server with no audio system it names the alternatives. Set `BIOROUTER_CLI_DICTATION_DEVICE` to a name from this list to dictate from that device instead of the default. Under a managed policy that turns live dictation off it exits `2` with the policy's sentence.

**Options:**

- **`--format <FORMAT>`**: `text` (default) or `json` (`"schema": 1`, with `available`, `reason`, `backend` and each device's `name` and `default`)

#### dictation test [options]

Record from the microphone for a few seconds and report what arrived: the device and its rate, how much audio came in against the time it took, how soon the first audio came, and the level. Nothing is transcribed and nothing is kept. It is the first run path on macOS: the first time it opens the microphone, macOS asks your terminal app (Terminal, iTerm2, Ghostty, VS Code) for permission, and a microphone that delivers only exact silence gets the sentence that says how to allow it (exit `3`). Like `dictate`, it runs only at your own terminal, never in an agent's shell. Enter stops early and Escape cancels (exit `4`).

**Options:**

- **`--seconds <N>`**: How long to record, 1 to 600 (default 5)

#### dictation history [command] [options]

The text of your dictations, newest first, kept on this computer in your local data folder (`~/.local/share/biorouter/dictation/history/` on macOS and Linux, `%LOCALAPPDATA%\UCSF\biorouter\data\dictation\history\` on Windows); never the audio. Biorouter keeps one entry for each dictation you start, in the desktop app, in a `biorouter serve` page, with `biorouter dictate` and with Ctrl+T in a terminal chat, so a text you dictated and then lost can be found again. A new dictation is private unless you turn on public by default, and a private one is shown only to you. The commands work offline, on the same history the desktop app uses on this account; no daemon is needed. See [dictation history](../dictation/history.md).

`history` alone lists, like `history list`. Without a terminal, or in an agent's shell (`BIOROUTER_TERMINAL` set), only public dictations are listed, with no count of the others, and every change except turning a setting off is refused with exit `2`. An id you may not list answers as a missing one ("No dictation with that id.", exit `1`).

| Command | What it does |
|---|---|
| `history [list] [--search WORDS] [--limit N] [--format text\|json]` | Lists your dictations, newest first, 50 unless `--limit` (1 to 5000) says otherwise. `--search` keeps those whose text holds the words, ignoring case. Text gives two lines each: the time, where it went, its length, its tier and its id, then the text on one line; `json` (`"schema": 1`) gives `entries` and `total` |
| `history show <ID> [--format text\|json]` | Prints one dictation's whole text alone on standard output, with its details on standard error, so `biorouter dictation history show <ID> \| pbcopy` copies just the text |
| `history delete <ID>` (alias `rm`) | Deletes one dictation |
| `history clear` | Deletes every dictation the listing shows, after you type `delete <count>`; one recorded while you answer is kept |
| `history publicize <ID>` | Makes a dictation public, so chats on public models may read it, after a warning and the typed word `public`. The warning says when the dictation used your private dictionary terms |
| `history privatize <ID>` | Makes a dictation private; asks nothing |
| `history settings [--keep on\|off] [--public-by-default on\|off]` | Prints the two settings, or changes them. **Keep** (on by default) keeps new dictations; **public by default** (off by default) saves new ones as public unless they go to a private chat or use your private terms. Turning either off works anywhere and asks nothing; turning one on asks first, at your own terminal only |

Under your organization's managed policy `history: false`, nothing new is kept, and `publicize`, `privatize` and turning a setting on are refused with exit `2`; listing, `delete`, `clear` and turning a setting off still work.

**Usage:**

```bash
biorouter dictation history
biorouter dictation history --search EPAS1 --limit 10
biorouter dictation history show dch_0b6e8c1a-5e8f-4c6e-9a7d-2f3e4b5c6d7e
biorouter dictation history settings --keep off
```

### dictate [options]

Dictate from this terminal's microphone with the local engine and your personal dictionary. The microphone opens at once; the model loads while you speak, and what you have finished saying is transcribed while you go on, so after the stop only your last few seconds are left to transcribe, however long you spoke. Press Enter to stop, or Escape (or Ctrl-C) to cancel. The text is then shown for review on the terminal: Enter uses it, `e` edits it, Escape discards it. Only after that does it go to standard output (or the clipboard), so `"$(biorouter dictate)"` and a pipe send nothing you have not seen. An Enter or `e` pressed in the first 0.3 s after the text appears does not count, so a held key, or a second press of the Enter that stopped the recording, cannot send it before you have read it. Nothing leaves the computer, and the recording is never written to disk.

It runs only for you, at your own terminal: in an agent's shell (`BIOROUTER_TERMINAL` set) it refuses with "Dictation records your microphone, so only you can start it, from your own terminal. Biorouter does not start it from an agent's shell.", and without a terminal it refuses and points at `biorouter transcribe`, both exit `2`. Where no microphone can be reached it says so before asking for any model: over SSH it gives the routes that work (`biorouter serve` and a tunnel, `biorouter dictate --copy` on your laptop and paste, or a recording copied over and transcribed), naming the port of a `biorouter serve` your own account already runs on that Linux computer (another account's service is never named), and on macOS over SSH it explains that macOS lets only the logged in desktop session use the microphone. A recording stops by itself at 10 minutes, with a warning 30 s before.

Once the text is out, it is kept in your [dictation history](../dictation/history.md) as a terminal dictation (a clipboard one with `--copy`), and for the `--session` chat when you name one, unless you pass `--no-history`.

Only your public dictionary terms shape the text unless you ask otherwise, because the text may go anywhere: `--private-terms` includes your private terms for this one recording after a warning you answer `y` to, and only at your own terminal with a private model configured.

**Options:**

- **`--copy`**: Put the text on the system clipboard instead of standard output. On Windows it is kept out of the cloud clipboard; on Linux, where a copy lasts only while its owner runs, it waits up to 60 s for you to paste. With no clipboard reachable (no display), the text is printed instead and the exit code is `5`
- **`--no-history`**: Keep this dictation out of your dictation history, and with `--copy` also ask clipboard managers not to keep the text in their history. Under WSL the copy goes through `powershell.exe Set-Clipboard`, which cannot keep it out of Windows clipboard history, so `--copy --no-history` is refused there before the microphone opens (exit `2`); run without `--copy` to print the text, or without `--no-history` to copy it anyway
- **`--format <FORMAT>`**: `text` (default) or `json` (`"schema": 1`, as `transcribe` writes it, with `destination` and the latency in `timings`: `stop_to_text_ms`, the tail that was left to decode, and the segments decoded while you spoke; on a failure `error_code` and `message`)
- **`--seconds <N>`**: Stop after N seconds, 1 to 600
- **`--session <SESSION_ID>`**: The chat the text is for. Its private dictionary terms are used only when the chat is private, you run this at your own terminal, and a private model is configured
- **`--private-terms`**: Let your private dictionary terms shape this one recording, after the warning; refused, exit `2`, without a terminal, in an agent's shell, or with no private model configured
- **`--language <LANGUAGE>`**: The language spoken, a two letter code such as `en`, or `auto`. Default: the dictation language
- **`--model <MODEL>`**: A speech model id from `biorouter dictation list`. Default: the model in use
- **`--no-dictionary`**: Dictate without the personal dictionary
- **`--no-review`**, **`-y, --yes`**: Print or copy the text without showing it for review first

**Environment:** `BIOROUTER_CLI_DICTATION_DEVICE` chooses an input device by the name `biorouter dictation devices` prints. On Linux, `BIOROUTER_DICTATION_RECORDER` names a command that writes raw 16 bit, 16 kHz, mono samples to its standard output, for an audio setup Biorouter's own capture does not reach, for example `BIOROUTER_DICTATION_RECORDER="arecord -q -f S16_LE -r 16000 -c 1 -t raw"`; it is started only when you start a recording.

**Exit codes:** `0` the text was written; `1` the transcription failed ("Transcription failed."); `2` declined to start (no terminal, an agent's shell, no microphone reachable here, the device would not open, policy, no engine, the processor, no model, `--private-terms` not admitted, `--copy --no-history` under WSL); `3` nothing was heard: no speech, under half a second, or only exact silence, which on macOS usually means your terminal app is not allowed to use the microphone; `4` cancelled; `5` `--copy` found no clipboard and printed the text.

**Usage:**

```bash
biorouter dictate
biorouter dictate --copy
biorouter run -t "$(biorouter dictate)"
biorouter dictate | biorouter crew send <channel> --input -
biorouter dictate --format json --no-review
```

### transcribe [options] `<FILE|->`

Transcribe a recording on this computer with the local engine and your personal dictionary, and print the text. Nothing leaves the computer, and nothing is kept in your dictation history. It reads WAV (any rate, depth and channel count), AIFF, FLAC, MP3, M4A and MP4 audio (AAC or Apple Lossless), raw AAC (ADTS) and Ogg (Vorbis or FLAC), or `-` for standard input, so a phone's or a Mac's voice memo needs no conversion, a Lossless one included; Opus and WebM are refused with an `ffmpeg` line that converts the file to WAV first. A recording may be up to 2 hours long, and standard input up to 200 MB. The command runs in cron, scripts, Docker and an agent's shell alike; in an agent's shell it uses only your public dictionary terms and records no use of them.

**Options:**

- **`--format <FORMAT>`**: `text` (default), `json` (a versioned object, `"schema": 1`: the text as corrected and as decoded, each correction in `changes`, the timed `segments`, the model, the language, `audio_s`, `bias_scope` and the timings; on a failure `error_code` and `message`), `srt` or `vtt`
- **`-o, --output <FILE>`**: Write the transcript to `FILE` instead of standard output
- **`--language <LANGUAGE>`**: The language spoken, a two letter code such as `en`, or `auto` to let the model decide. Default: the dictation language, `en` unless changed. `--format json` reports `auto` as given, not the language the model found
- **`--model <MODEL>`**: A speech model id from `biorouter dictation list`. Default: the model in use
- **`--session <SESSION_ID>`**: The chat the transcript is for. Its private dictionary terms are used only when the chat is private, you run this at your own terminal, and a private model is configured; otherwise only public terms are used, with no sign of the difference
- **`--context-file <FILE>`**: Text the recording is about (at most 4 KB is read). It ranks the dictionary terms that steer the transcript and is never sent anywhere
- **`--no-dictionary`**: Transcribe without the personal dictionary

**Exit codes:** `0` the text was written; `1` the input could not be read or decoded, the output could not be written, or the engine failed; `2` refused before anything was attempted (no engine, the processor, policy, no model, an unknown or uninstalled model, a language the model cannot take); `3` no speech was heard, or the recording was under half a second; `4` stopped with Ctrl-C.

Each `transcribe` loads its own copy of the model, so running many at once is slower than running them one after another: eight at once took 16 s in all, about 2 s each, while the same eight run one after another take about 2.6 s (0.33 s each).

**Usage:**

```bash
biorouter transcribe memo.mp3
biorouter transcribe interview.wav --format srt -o interview.srt
ffmpeg -i memo.m4a -ar 16000 -ac 1 -f wav - | biorouter transcribe -
biorouter transcribe notes.flac --context-file abstract.txt --format json
```

### dictionary

Manage your personal dictionary: the words dictation should spell your way, such as UCSF or Biorouter. Dictation steers recognition toward these terms and corrects close misses to them. There is one dictionary per account, in `<config>/dictionary/`; the commands work on it directly under its lock, with no daemon, and a term one terminal adds is listed by another at once. Each command prints the folder and account it acts on to stderr, so standard output stays clean for `list` and `export`.

A term is public, used for dictation into any chat, or private (`--private`), used only for dictation into chats on private models. A term may hold up to 64 characters and six words, and cannot be a web or email address, a file path, digits alone or something that looks like a key.

Every change except `import` needs you at an interactive terminal (exit `2` otherwise), and every change, `import` included, is refused in an agent's shell. Without a terminal, `list` and `export` show public terms only, and give no count of the rest. A question answered with Escape or a blank changes nothing and exits 0. Design: [dictionary](../dictation/dictionary.md).

#### dictionary list [options]

List the terms: written form, status, tier, source, uses and id. Alias: `ls`.

**Options:**

- **`--format <FORMAT>`**: `text` (default), `json` or `csv`
- **`--status <STATUS>`**: `active`, `suggested` or `all` (default)

#### dictionary add [options] `<TERM>...`

Add one or more terms. A term already there is reported, not added twice, and a term with the same letters as one you have (`Epas1` beside `EPAS1`) is added with a note.

**Options:**

- **`--spoken <FORMS>`**: How you say the term, comma separated; may repeat. With one term at a time
- **`--private`**: Use the terms only when dictating into chats on private models

#### dictionary edit [options] [TERM]

Change a term's spelling or its spoken forms. A term that is both public and private is named by `--id`.

**Options:**

- **`--id <ID>`**: The entry's id
- **`--term <NEW>`**: The new spelling
- **`--spoken <FORMS>`**: How you say the term, comma separated; replaces the spoken forms

#### dictionary remove `<TERM|--id <ID>>`

Remove terms; `--id` may repeat. A removed term stays out of automatic suggestions until you add it again. Alias: `rm`.

#### dictionary review

Review the terms the agent or Biorouter suggested, and the agent's terms you have not reviewed: choose the ones to keep, then whether to dismiss the rest.

#### dictionary accept `<ID>...` and dictionary dismiss `<ID>...`

Accept or dismiss suggestions by id, as `list --status suggested` shows them. `dismiss` deletes the row an id names with its tombstone, so a dismissed term is not suggested again. Known difference, to be narrowed: today `dismiss` does this for any row you can list, a term you added included, while the Dictionary page dismisses suggestions only; a later release makes `dismiss` act on suggestions only and answer any other id as not found.

#### dictionary import [options] `<FILE|->`

Merge terms from a file, or from standard input with `-`; an import never deletes. It reads one term per line (`EPAS1 = epas one, e pass one` adds spoken forms, and `#` after a space or at the start of a line begins a comment), CSV or TSV with a `written,spoken_forms,note` header, or a Biorouter export. It is the one change that works without a terminal, so the sync below can pipe into it, and it prints `Imported: <n> new, <n> merged, <n> duplicate, <n> invalid.` with a line for each refused row.

**Options:**

- **`--format <FORMAT>`**: `txt`, `csv`, `tsv` or `json`. Default: from the file's extension; standard input needs it unless it is an export
- **`--dry-run`**: Print what would change, and change nothing

#### dictionary export [options] [FILE|-]

Write your active terms as JSON, to standard output by default. The file carries no ids, chat ids or usage.

**Options:**

- **`--include-private`**: Include private terms, after a warning that the file leaves Biorouter. Needs your own terminal and a private model configured on this computer; on macOS and Linux a file that holds private terms is made readable by you alone

To use one computer's terms on another, for example a server you reach over SSH:

```bash
biorouter dictionary export - | ssh <host> biorouter dictionary import -
```

#### dictionary publicize [TERM] and dictionary privatize [TERM]

Make a private term public, or a public term private, after you type the term to confirm. `publicize` first warns that the term may then appear when you dictate into chats on public models. `--id <ID>` names one row when the term is both public and private.

#### dictionary settings [options]

Show the dictionary's settings, or change them. Raising a setting asks for confirmation; lowering one does not.

**Options:**

- **`--agent-writes <MODE>`**: What the agent's terms do: wait for you (`suggest`), go in when you ask or agree (`on_request`, the default), or go in at once (`add`)
- **`--learn-from-chats <ON|OFF>`**: Suggest words from the messages you type in chats on public models, on this computer; you keep or dismiss each one

#### dictionary suggestions [list|keep|dismiss|scan]

The words waiting for you to keep or dismiss: words found in your own messages (**Suggest words from my messages**, `settings --learn-from-chats on`) and the agent's suggested terms. Listing works without a terminal, which lists only public words; keeping, dismissing and finding words need you at an interactive terminal and are refused in an agent's shell.

- **`suggestions`** or **`suggestions list`** (`ls`), with **`--format text|json`**: one line per word, with where it came from and its id. When you have dismissed most suggested words, it also says that Biorouter now waits for more chats before suggesting a word, and how to turn suggestions off.
- **`suggestions keep TERM|ID…`** and **`suggestions dismiss TERM|ID…`**: name words by spelling or by id. A dismissed word is never suggested again. Each keep or dismiss of a word found in your messages counts toward how many chats a word needs (two, or more when you dismiss most); the counts stay in your dictionary on this computer.
- **`suggestions scan`**: read your own chats on public models from the last 30 days, at most 100, once, and suggest the words that show up in two or more of them. It shows its progress and ends with what it found; Ctrl+C stops it after the chat it is reading and keeps what it found. It needs suggestions on.

```bash
biorouter dictionary settings --learn-from-chats on
biorouter dictionary suggestions scan
biorouter dictionary suggestions
biorouter dictionary suggestions keep EPAS1 HIF2A
biorouter dictionary suggestions dismiss getValue
```

#### dictionary clear [options]

Delete every term, after you type `delete <n>` to confirm. Only the terms you were shown are deleted, so a term another process adds meanwhile stays.

**Options:**

- **`--suggested-only`**: Delete only the suggestions

**Usage:**

```bash
biorouter dictionary add EPAS1 --spoken "epas one"
biorouter dictionary add --private KOVALIN7
biorouter dictionary list --format csv
biorouter dictionary import terms.txt --dry-run
biorouter dictionary export terms.json
```

### usage [options]

Report token and cost usage for a range, grouped by day, month, model, provider or chat, with
the month to date below. The same report as the desktop app's Usage and cost report.

**Options:**

- **`--from <YYYY-MM-DD>`**: Start of the range, local time. Defaults to 30 days ago
- **`--to <YYYY-MM-DD>`**: End of the range, local time and inclusive. Defaults to today
- **`--by <day|month|model|provider|chat>`**: How to break the range down. Defaults to `day`
- **`--by-model`**: The same as `--by model`
- **`--json`**: Print machine-readable JSON
- **`--csv`**: Print the rows as comma-separated values, with the columns `group`, `name`, `date`,
  `model`, `provider`, `chat_id`, the token columns, `turns`, `decision_requests`, `cost_usd`
  and `cost_note` (`unpriced` or `lower bound`). The desktop report's Export writes the same
  columns

**By chat.** Each chat's row counts its subagents (the table says how many). Scheduled runs are
rows of their own. Chats you deleted share one row, `Deleted chats`, because their usage is kept
without the chat. `--json` names each row's chat under `chat`, with its id for a chat that
still exists.

**Decision models.** Calls to decision models about a chat (monitors, the `decide` tool, phase
gates, decision chats, `biorouter decide --session`) count in TOTAL, COST and the monthly limit,
and never in TURNS. With `--by-model` a decision model's row is labelled with its name and
`(decision model)`, Baseten's by their short names (`mammoth-1 (decision model)`), and shows a
dash in TURNS. The range table and the month summary each add one line:

```text
Decision models: 600 requests, 1,200,600 tokens, $0.12. Counted in TOTAL and COST, not in TURNS.
```

The second sentence is on the table's line only. A local decision model has no price, so it
counts as $0 and does not mark the totals as incomplete. A Baseten decision model with no known
price does, because Baseten billed it. The line's cost tells the two apart: `not metered` when
every request went to a local model, `$X, some not metered` when local requests sit beside priced
ones, `cost unavailable` when the requests went to a Baseten model with no known price (that
model's own row shows `—`), and `$X, some unavailable` when such requests sit beside priced ones. `--json` carries the same split
as `decisionRequests` and `decisions` on each row and on the totals, where `decisions.hasUnmetered`
marks requests to a local model and `decisions.hasUnpriced` requests to a hosted one with no
known price. A decision with no chat is not in this report; `biorouter decide` prints its
usage on stderr instead. See
[Usage and billing](../agent-loop/decision-models.md#usage-and-billing).

**Usage:**

```bash
biorouter usage
biorouter usage --by-model --from 2026-09-01
biorouter usage --by chat --from 2026-12-01
biorouter usage --by provider --from 2026-01-01 --csv > usage.csv
```

### setup-path

Install the `biorouter` command onto your PATH. Alias: `install-cli`.

**Usage:**

```bash
biorouter setup-path
```

### completion `<SHELL>`

Generate the shell autocompletion script. `<SHELL>` is one of `bash`, `elvish`, `fish`, `powershell` or `zsh`.

**Options:**

- **`--bin-name <BIN_NAME>`**: Generate the script for a different binary name. Default is `biorouter`

**Usage:**

```bash
biorouter completion zsh > ~/.biorouter-completion.zsh
```

## Session management

> **Note.** biorouter stores sessions in a SQLite database (`sessions.db`) rather than individual `.jsonl` files, a change introduced in version 1.10.0. Sessions that predate the change are automatically imported into the database. Legacy `.jsonl` files remain on disk but are no longer managed by biorouter.

### session [options]

Start or resume interactive chat sessions.

**Basic Options:**

- **`--session-id <session_id>`**: Specify a session by its ID (e.g., '20251108_1')
- **`-n, --name <name>`**: Give the session a name
- **`--path <path>`**: Legacy parameter for specifying session by file path
- **`-r, --resume`**: Resume a previous session
- **`--history`**: Show previous messages when resuming a session
- **`--shared-daemon`**: Run the chat through the shared Biorouter daemon. Use this option from your own terminal. From an agent’s shell, it exits with status 2.
- **`--debug`**: Enable debug mode to output complete tool responses, detailed parameter values, and full file paths. An `execute_code` call also shows its script and every argument of each call the script made (see [Code Execution](../extensions/built-in/code-execution.md#what-the-terminal-shows))
- **`--max-tool-repetitions <NUMBER>`**: Set the maximum number of times the same tool can be called consecutively with identical parameters. Helps prevent infinite loops.
- **`--max-turns <NUMBER>`**: Set the maximum number of turns allowed without user input (`0` means Unlimited, the default)

**Model Options:**

- **`--provider <PROVIDER>`**: Override `BIOROUTER_PROVIDER` for this run. Available providers include `openai`, `anthropic`, `google`, `ollama`, `llamacpp` and `databricks`
- **`--model <MODEL>`**: Override `BIOROUTER_MODEL` for this run. The model must be supported by the provider in use

**Extension Options:**

- **`--with-extension <command>`**: Add stdio extensions
- **`--with-streamable-http-extension <url>`**: Add remote extensions over Streamable HTTP
- **`--with-builtin <id>`**: Enable built-in extensions (e.g., 'developer', 'computercontroller')

**Usage:**

```bash
# Start a basic session
biorouter session -n my-project

# Resume a previous session
biorouter session --resume -n my-project
biorouter session --resume --session-id 20251108_2
biorouter session --resume --path ./session.json    # exported session
biorouter session --resume --path ./session.jsonl   # legacy session storage

# Start with extensions
biorouter session --with-extension "npx -y @modelcontextprotocol/server-memory"
biorouter session --with-builtin developer
biorouter session --with-streamable-http-extension "http://localhost:8080/mcp"

# Advanced: Mix multiple extension types
biorouter session \
  --with-extension "echo hello" \
  --with-streamable-http-extension "http://localhost:8080/mcp" \
  --with-builtin "developer"

# Control session behavior
biorouter session -n my-session --debug --max-turns 25
```

### session list [options]

List all saved sessions. A chat that has asked decision models shows how many calls it made at
the end of its row (`- 642 decisions`), and the JSON carries it as `decision_count`. The calls
themselves are listed by [`session decisions`](#session-decisions-options), never as rows here.

**Options:**

- **`-f, --format <format>`**: Specify output format (`text` or `json`). Default is `text`
- **`--ascending`**: Sort sessions by date in ascending order (oldest first)
- **`-w, --working_dir <path>`**: Filter sessions by working directory
- **`-l, --limit <number>`**: Limit the number of results
- **`--subagents`**: Include subagent runs, nested under the session that spawned them (and sessions that have no messages)
- **`--include-empty`**: Include sessions that have not recorded a message yet — what a `biorouter` run that exited before its first prompt, `doctor --fix` and `term init` leave behind. They are hidden by default, as they are in the desktop app's History

**Usage:**

```bash
# List all sessions in text format (default)
biorouter session list

# List sessions in JSON format
biorouter session list --format json

# Sort sessions by date in ascending order
biorouter session list --ascending

# Filter sessions by working directory
biorouter session list -w ~/projects/myapp

# List only the 10 most recent sessions
biorouter session list --limit 10

# Show subagent runs too, grouped under the session that spawned them
biorouter session list --subagents
```

#### Listing subagent runs

By default a listing shows only your own chats and scheduled runs — the work an
agent delegates to a subagent is filtered out, so a fan-out of five children is
invisible from the terminal. `--subagents` includes those runs and nests each one
under the session that spawned it:

```text
20260731_1 - Migration review - 2026-07-31 15:04:11 UTC
  └─ audit the migration for data loss [◐ running]  20260731_2  gpt-5.5  14 msgs  2026-07-31 15:09
  └─ benchmark the covering index [● completed]  20260731_3  gpt-5.5  8 msgs  2026-07-31 15:07
```

Each child line carries its own label, its session id, the model it ran on and its message count —
enough to tell two siblings of one fan-out apart, and enough to hand the id to
`biorouter session --resume` or `biorouter session watch`. The state is the one
[`session subagents`](#session-subagents-options) draws: `◐ running` while the
daemon reports a turn in flight, otherwise the outcome the run recorded when it
ended (`● completed`, `⏸ blocked`, `✗ failed`, `✗ incomplete`). A run that is not
running and recorded no outcome reads `· ended`. In `--format json` each row
carries the same `outcome` (or `null`) and `model` fields.

Two behaviours differ from a plain listing:

- **`--limit` counts top-level sessions, not rows.** `--limit 5` returns five
  parents with all of their children, rather than five rows total. Truncating
  before grouping would let one parent's six children consume the whole budget.
- **Live/finished state is read from a running daemon**, which is the only
  authority on it (`biorouterd` tracks in-flight turns in memory). When no daemon
  can be reached — none running, or `BIOROUTER_SERVER__SECRET_KEY` not set or not
  matching — a run with no recorded outcome reads `· state unknown` and the reason
  is printed once on stderr. It never reads `ended`, because "finished" and "not
  knowable from here" are different answers and only one of them is safe to guess.
  A recorded outcome is shown either way, because it was written when the run ended.

`--name` resolves subagent runs too, so a run found this way can be addressed by
its label as well as by its id.

### session remove [options]

Remove one or more saved sessions.

**Options:**

- **`--session-id <session_id>`**: Remove a specific session by its session ID — any session, including a subagent run or a session with no messages
- **`-n, --name <name>`**: Remove the one session carrying this name. When several sessions share it (every session a bare `biorouter` creates is listed as `New chat` until it is renamed), nothing is removed and the matching IDs are listed
- **`-r, --regex <pattern>`**: Remove every session whose ID matches a regex pattern, among the sessions `session list` shows. A pattern that matches no session removes nothing and exits with status `1`, as a `--name` that names no session does
- **`--include-empty`**: With `--regex` or the picker, also match sessions that have not recorded a message yet
- **`--subagents`**: With `--regex` or the picker, also match subagent runs (and sessions with no messages)
- **`-y, --yes`**: Remove without asking for confirmation. Required when the command is not run from a terminal
- **`--path <path>`**: Remove a specific session by its file path (legacy)

**Usage:**

```bash
# Interactive removal (prompts you to choose sessions)
biorouter session remove

# Remove a specific session by ID
biorouter session remove --session-id 20251108_3

# The same, from a script: no confirmation prompt
biorouter session remove --session-id 20251108_3 --yes

# Remove a specific session by name
biorouter session remove -n my-project

# Remove all sessions starting with "project-"
biorouter session remove -r "project-.*"

# Remove all sessions containing "migration"
biorouter session remove -r ".*migration.*"
```

> **Warning.** Session removal is permanent and cannot be undone. Unless you pass `--yes`, biorouter shows which sessions will be removed and asks for confirmation before deleting. Asking needs a terminal: without one — in a script or a pipe, even with `y` piped in — the command removes nothing and exits with status `2`, asking for `--yes`.

Removing a session also removes its per-turn usage records — which model and provider answered each reply, when, and how many tokens it used — whether you remove it here or delete it from the desktop app's chat history. The tokens it spent are first added to an anonymous total, kept per day, model and provider with nothing that identifies the chat, so `biorouter usage` and the desktop app's Usage panel still match your provider's own billing meter. The Home heatmap and its token tiles count only the chats that still exist.

It removes the rest of what was kept under the session's ID too: the chat's text in the search index that Chat Recall reads, its checkpoints (the records and the snapshots of its working directory), and any cross-institution data flow you accepted in it. Biorouter also no longer hands a removed session's ID to the next session it creates, so nothing still kept under that ID can be read as a newer chat's. (Before, removing the newest chat of the day and starting another gave the new chat the same ID.) Subagent runs the chat started are separate sessions and are kept; `session list --subagents` shows them, and you can remove them with `--session-id` or `--regex ... --subagents`.

### session export [options]

Export sessions in different formats for backup, sharing, migration, or documentation purposes.

**Options:**

- **`--session-id <session_id>`**: Export a specific session by ID
- **`-n, --name <name>`**: Export a specific session by name
- **`--path <path>`**: Export a specific session by file path (legacy)
- **`-o, --output <file>`**: Save exported content to a file (default: stdout)
- **`--format <format>`**: Output format: `markdown`, `json`, `yaml`. Default is `markdown`

With no `--session-id`, `--name` or `--path`, `export`, `diagnostics`, `rename` and `diverge` open a picker. The picker needs a terminal: without one, the command names the flags to use instead and exits with status `2`.

**Export Formats:**

- **`json`**: Complete session backup preserving all data including conversation history, metadata, and settings
- **`yaml`**: Complete session backup in YAML format
- **`markdown`**: Default format that creates a formatted, readable version of the conversation for documentation and sharing

A private chat is exported only when the terminal runs a private model and you approve your computer's own sign-in. A chat that a Crew grant restricts is never exported.

**Usage:**

```bash
# Interactive export (the picker needs a terminal)
biorouter session export

# Export specific session as JSON for backup
biorouter session export -n my-session --format json -o session-backup.json

# Export specific session as readable markdown
biorouter session export -n my-session -o session.md

# Export to stdout in different formats
biorouter session export --session-id 20251108_4 --format json
biorouter session export -n my-session --format yaml

# Export session by path (legacy)
biorouter session export --path ./my-session.jsonl -o exported.md
```

### Live-session commands and the daemon

`session watch`, `session send`, `session attach`, and `session cancel` do not open an agent in your terminal. They talk to a running `biorouterd` over HTTP, and the daemon stays the only writer to the conversation — which is what makes it safe to join a session another process is already running.

Each of them needs two things:

- **A daemon listening on `127.0.0.1`.** The port comes from `BIOROUTER_PORT`, defaulting to `3000`. If nothing answers, the command stops with `no Biorouter daemon is listening on 127.0.0.1:<port>`.
- **`BIOROUTER_SERVER__SECRET_KEY` set in your shell, matching the key the daemon was started with.** `biorouterd` generates a random key when the variable is unset, and no client can then authenticate. Start the daemon with a key you choose and reuse it:

```bash
BIOROUTER_SERVER__SECRET_KEY=<key> biorouterd agent
BIOROUTER_SERVER__SECRET_KEY=<key> biorouter session watch <session_id>
```

A mismatched key surfaces as `HTTP 401` with that hint attached.

**The user-action key, when the daemon has one.** A daemon started with a user-action key (its
SHA-256 digest piped to `biorouterd agent` on stdin) wants the raw key before it lets anyone stop or
steer a turn, and before it takes a message into a subagent's session. `send`, `attach` and `cancel`
never ask for it up front: each makes its request without the key, and only if the daemon refuses
it for want of one asks you for it once, without echo, and tries again. `attach` asks as it joins,
before it reads anything you type. A daemon started without a key — `biorouter serve`, or
`biorouterd agent` with nothing piped in — is never asked about one. Such a daemon refuses every
request to stop, steer or send to a subagent's session, and the command prints its reason. To supply the key
without a prompt, pass `--user-action-key-stdin` and pipe the raw key as the first line of stdin.
Never put it in an argument, an environment variable or a config file. See
[Workspace control](../agent-loop/workspace-control.md#as-subcommands-you-type) for how to start a
daemon with a key.

Crew commands that query the shared daemon, such as `crew status`, `crew history`, `crew search` and `crew watch`, require your own terminal. In an agent’s shell they exit with status 2. The chat can use `crew__read` and `crew__change` directly. `crew daemon status` still works from an agent’s shell.

### session watch [options]

Stream a session's live events into your terminal — the same frames biorouter Desktop renders, printed as lines. Watching is read-only: it never writes to the conversation, and stopping the watch never stops the session.

A reply the model streams prints as one `[assistant]` line that fills in as the text arrives, not as one line per chunk. `send` and `attach` print it the same way.

**Requires a running daemon.** See [Live-session commands and the daemon](#live-session-commands-and-the-daemon).

**Arguments:**

- **`<SESSION_ID>`** (required): The session to observe

**Options:**

- **`--follow`**: Keep watching after the current turn ends. Without it, `watch` exits as soon as the session reports a finish or an error

**A chat with nothing running.** Without `--follow`, a chat this command can see that has no
running turn gets one line on stderr, "nothing is running in session 20251108_2, so there is no
turn to watch. To wait for its next turn, add --follow.", and the command exits 0. A chat it
cannot see (a private chat, for example, because `watch` sends no proof that a person acted)
still opens the stream, and the daemon's refusal is what is printed.

**Usage:**

```bash
# Watch the running turn and exit when it ends
biorouter session watch 20251108_2

# Keep watching across turns until you press Ctrl+C
biorouter session watch 20251108_2 --follow
```

### session send [options]

Send a prompt into an existing session and stream the resulting turn, without opening an interactive chat. This is the scriptable equivalent of typing one message into a session.

**Requires a running daemon.** See [Live-session commands and the daemon](#live-session-commands-and-the-daemon).

**Arguments:**

- **`<SESSION_ID>`** (required): The session to send to
- **`<TEXT>`** (required): The prompt text

**Options:**

- **`--no-wait`**: Return as soon as the daemon accepts the turn, printing `[started] turn <turn_id> in session <session_id>`, instead of streaming it to completion
- **`--user-action-key-stdin`**: Read the raw user-action key from the first line of stdin instead of being asked for it when the daemon wants it. See [the user-action key](#live-session-commands-and-the-daemon)

**Usage:**

```bash
# Send a prompt and watch the turn to completion
biorouter session send 20251108_2 "summarize what you have found so far"

# Kick off a turn and return immediately
biorouter session send 20251108_2 "run the full test suite" --no-wait
```

A turn started with `--no-wait` runs on in the daemon: `biorouter session watch
<session_id>` follows it and `biorouter session cancel <session_id>` stops it.
The daemon stops a turn once nothing has been attached to its reply stream for
five minutes, and `session watch` does not count as attached — so `--no-wait`
suits turns shorter than that. Leave `--no-wait` off for a longer one.

### session attach [options]

Join a session that is running *right now*. `attach` prints the conversation so far, then follows it live, and anything you type is delivered into the running turn (or starts a new one if the session is idle).

**Requires a running daemon.** See [Live-session commands and the daemon](#live-session-commands-and-the-daemon).

**Arguments:**

- **`<SESSION_ID>`** (optional): The session to attach to

**Options:**

- **`--name <NAME>`**: Attach by session name instead of ID. Refuses, and lists the candidates, if several sessions share that name
- **`--of <PARENT_ID>`**: Attach to the running subagent of this parent session. Errors, listing what it found, if that parent has no subagent with a turn in flight or has more than one
- **`--read-only`**: Observe only — do not read stdin and do not send anything
- **`--user-action-key-stdin`**: Read the raw user-action key from the first line of stdin, before the lines you steer with, instead of being asked for it when the daemon wants it. See [the user-action key](#live-session-commands-and-the-daemon)

Give **exactly one** target: a session ID, `--name`, or `--of`. Passing none, or more than one, is an error. `biorouter session list --subagents` lists the sessions and subagent runs you can address.

`Ctrl+C` detaches and leaves the session running. If a turn *you* started from here is still streaming, the first `Ctrl+C` warns that leaving would cancel it; press it again to leave anyway.

Type `/dictate` on its own line to record locally while the session keeps running. The transcript is shown with `Send? [y/N]`; only `y` or `yes` sends it. Enter alone defaults to No. Ctrl+C during recording cancels the recording and leaves the attached turn running. A read-only attachment does not accept input.

**Usage:**

```bash
# Join a running session by ID
biorouter session attach 20251108_2

# Join by name
biorouter session attach --name migration-review

# Join the running subagent of a parent session
biorouter session attach --of 20251108_2

# Follow a run without being able to steer it
biorouter session attach 20251108_2 --read-only
```

> **Note.** Use `attach`, not `session --resume`, on a session that is running. Resuming builds a second agent over the same conversation inside your CLI process, and that agent does not share the daemon's turn lock — leaving two uncoordinated writers on one session. Reserve `--resume` for finished transcripts.

### session cancel

Stop the turn a session is currently running. This is the same action as the Stop button in biorouter Desktop.

**Requires a running daemon.** See [Live-session commands and the daemon](#live-session-commands-and-the-daemon).

**Arguments:**

- **`<SESSION_ID>`** (required): The session whose running turn should be stopped

**Options:**

- **`--user-action-key-stdin`**: Read the raw user-action key from the first line of stdin instead of being asked for it when the daemon wants it. See [the user-action key](#live-session-commands-and-the-daemon)

Cancelling is idempotent: a session with no turn in flight is not an error, it reports `nothing to cancel: this session had no turn in flight`.

A turn it stops keeps your message and one note that the turn was cancelled, the same note the desktop's Stop and Ctrl-C in a terminal chat leave.

**Subagents.** A cancel also stops every subagent the chat started that still has work in flight
(a delegated run, running or queued; a later turn in its tab; a continuation waiting to start),
even when the chat itself was idle, and prints a second line, "Also stopped 2 subagents this chat
started." ("1 subagent" for one). Each stopped subagent ends `incomplete`, and its result opens
"Stopped because the person stopped the chat that started this subagent." Ctrl-C during a turn in
`biorouter session` (the terminal UI and the classic REPL) and in `biorouter run` does the same and
prints the same line. Cancelling a tool approval ends the turn and leaves the subagents running.

**Usage:**

```bash
# Stop the turn a session is running
biorouter session cancel 20251108_2
```

### session subagents [options]

List the subagents a session started, oldest first, with what each one is doing and how it is set up. This is the terminal counterpart of the list in the chat's side panel in biorouter Desktop.

**Arguments:**

- **`<SESSION_ID>`** (required): The parent chat whose subagents to list

**Options:**

- **`-f, --format <FORMAT>`**: Output format: `text` (default) or `json`. The JSON is exactly what the daemon's `GET /sessions/{session_id}/subagents` route answers, with camelCase fields and snake_case status values
- **`--watch`**: Redraw every 2 seconds until you press `Ctrl+C`. On a terminal the text redraws in place; piped, or with `--format json`, one frame is printed per refresh
- **`--user-action-key-stdin`**: Read the raw user-action key from the first line of stdin, so a daemon that holds a key lists a private chat's subagents. See [the user-action key](#live-session-commands-and-the-daemon)

**What it prints.** When the chat's agent declared a phase plan, the plan comes first: its title, then one line per phase with the phase's status, title and progress (`done/total`, plus how many are running, blocked, failed or quiet). Then one numbered entry per subagent:

```text
Plan: Migrate the auth layer
  ● Research        3/3 done
  ◐ Implementation  1/4 done · 2 running · 1 quiet
  ○ Verification    0/0 done

Subagents of session 20261104_1 (2):
  1. ● survey the auth code (researcher)  completed · phase Research
       20261104_2  gpt-5.5  3 ext · 1 skill · 0 kb  12 tool calls  1m42s
       Found three call sites that bypass the session check.
  2. ◐ port the login handler  running · quiet 4m00s · phase Implementation
       20261104_5  gpt-5.5  2 ext · 0 skills · 1 kb  7 tool calls  6m10s

Follow a running one: biorouter session attach <session id>. Read a finished one: biorouter session export --session-id <session id>.
```

A gated phase's line adds who set its gate and your decision, as in "· gate set by the agent,
passed by you", and " · needs you" when the gate waits for you; a phase an earlier gate holds adds
" · waits for the gate after Build". A subagent a monitor stopped shows the monitor's sentence as its last
line ("Stopped by monitor 'Off task' (set by this chat's agent): …"). To see or change the gates
themselves, use [`session gates`](#session-gates).

The status glyphs are `○` queued, `◐` running (or stopping), `●` completed, `⏸` blocked (it stopped to ask its parent a question), `✗` failed or incomplete, `⊘` interrupted (its process went away mid-run) and `·` unknown. "Quiet" means a running subagent has recorded no activity for 3 minutes or more, the same threshold the phase line counts with and the desktop panel and the TUI pane use. It is a hint, not a verdict that the run is stuck. The last line of an entry is the first line of the subagent's result, its error, or the question it is blocked on.

**With and without a daemon.** When a daemon is reachable (see [Live-session commands and the daemon](#live-session-commands-and-the-daemon)), the list comes from it, so a subagent's live state is known. Without one, the list is read from the local session store and a note on stderr says so: a subagent that was running then reads as interrupted or unknown, because nothing in your terminal is running it. A daemon that answers and refuses is never worked around this way.

**Privacy.** A private chat's subagents are listed only to a caller that may open the chat, exactly as `GET /sessions/{session_id}` decides. A terminal configured for a public model is refused a private chat on either path, and a subagent more private than its parent is left out of the list and out of every phase's counts.

**Usage:**

```bash
# List a chat's subagents
biorouter session subagents 20261104_1

# Keep the list on screen while the work runs
biorouter session subagents 20261104_1 --watch

# The same data for a script
biorouter session subagents 20261104_1 --format json
```

### session decisions [options]

List the decision-model calls one chat made. Decision models can be asked thousands of times in
one chat (a monitor after every iteration, a `decide` call over hundreds of chunks), so the
output leads with aggregates and pages through individual calls. This is the terminal counterpart
of the desktop's decision history view.

**Arguments:**

- **`<SESSION_ID>`** (required): The chat whose decisions to list

**Options:**

- **`--source <SOURCE>`**: Only calls from `monitor`, `tool` (the agent's `decide` tool), `gate`
  (a phase gate), `chat` (a chat whose main model is a decision model) or `adhoc` (a
  `biorouter decide --session` call)
- **`--origin-id <ID>`**: Only calls from one monitor, tool call or phase
- **`--turn <TURN_ID>`**: Only calls made in one turn
- **`--batch <BATCH_ID>`**: Only calls of one `decide` batch
- **`--outcome <OUTCOME>`**: Only `passed`, `failed`, `decided`, `error` or `refused` calls
- **`--min-p <P>`**, **`--max-p <P>`**: Only calls whose lowest pass probability is in the range
- **`--errors`**: Only calls that ended in an error or were refused
- **`-l, --limit <N>`**: Calls per page, 1 to 200 (20 by default); a value outside that range is
  refused
- **`--before <CURSOR>`**: The next page: the cursor the previous page's last line printed
- **`--json`**, **`--format json`**: Print the summary and the page as JSON (the two spellings
  are the same, here and in `session monitors list` and `session gates`)
- **`--user-action-key-stdin`**: Read the raw user-action key from the first line of stdin, so a
  daemon that holds a key lists a private chat's decisions

**What it prints.** First the aggregates, one line per source and criterion (count, how many
met the threshold and how many did not, errors, the last answer and its probability, the model),
then one line per source for each recent turn. The counts are in each source's words: a
monitor's checks "fired" or were "quiet", a gate's "passed" or were "not passed", and any other
call "passed the threshold" or "did not". `--json` and `--outcome` keep `passed` and `failed`. A
probability beside an answer is that answer's own (`no  P 0.69`, never P(yes) beside a no); where
the newest call was not read, the aggregate's probability is the watched answer's and reads
`threshold P`. A turn is shown by the last eight characters of its id, which tell turns apart (the first eight
are a clock and repeat within a minute). A page of calls follows, newest first: the time, the source, the
criterion (and the chunk), the answers, the probability, the outcome, the model and the latency.
A model is named by its short name: an Ollama tag as it is (`tev1:0.8b`), and a Baseten model by
its alias (`joey-1`), never by the slug the log records; `--json` keeps the slug.

```text
Decisions in session 20261104_1: 618 calls

By source:
  monitor  Form reached  18 checks · 18 quiet · last no · P 0.69 █████▌░░ · tev1:0.8b
  tool     decide        600 calls · 41 passed the threshold · 557 did not · 2 errors · last yes · P 0.93 ███████▌ · tev1:0.8b

Recent turns:
  c3d4e5f6  monitor  Form reached  18 checks · 18 quiet · last P 0.31 · 10:42:01 to 10:44:12

Calls, newest first (20 of 618):
  11-04 10:44:12  monitor  Form reached  no  P 0.69 █████▌░░  quiet  tev1:0.8b  22 ms
  ...
More: biorouter session decisions 20261104_1 --before <cursor>
```

**With and without a daemon, and privacy.** As for [`session subagents`](#session-subagents-options):
with a reachable daemon the calls come from it; without one they are read from the local session
store and a note on stderr says so. A private chat's decisions are listed only to a caller that
may open the chat, on either path.

**Usage:**

```bash
# A chat's decision activity, aggregates first
biorouter session decisions 20261104_1

# The errors of one decide batch
biorouter session decisions 20261104_1 --source tool --batch <batch id> --errors

# The calls of one turn, 50 at a time, as JSON
biorouter session decisions 20261104_1 --turn <turn id> --limit 50 --json
```

### session monitors

List, add or remove the decision-model monitors that watch a chat. A monitor asks a decision
model one question about the chat's recent messages after each agent iteration, or once as a turn
ends. When the probability of the wanted answer reaches its threshold (or falls below it, for a
`--below` monitor), it stops the turn, shows a notice, or tells the model. A turn that ran
monitors shows one summary line per monitor, never one line per check, and counts its checks
as fired or quiet ("Monitor Form reached: 18 checks this turn · 18 quiet · last P 0.31"). A chat takes at most 8
monitors. They are the same monitors the desktop's Monitors dialog edits, and a change applies at
the chat's next check, in a running turn too.

**Arguments:**

- **`<SESSION_ID>`** (required): The chat
- **`list [--json | --format json]`**: The chat's monitors and its default decision model
- **`add`**: Add a monitor, with the options below
- **`remove <MONITOR>`**: Remove a monitor by its id or name

**`add` options:**

- **`--name <NAME>`** (required): A short name, at most 60 characters. The id is made from it
- **`--ask <QUESTION>`** (required): The question about the chat's recent messages
- **`--threshold <P>`** (required): Fire when the probability of the wanted answer is at least `P`
  (above 0, at most 1), or falls below it with `--below`
- **`--below`**: Fire when the probability falls below `--threshold` instead of reaching it
- **`--action <ACTION>`**: `notify` (the default) shows a notice, `stop` ends the turn and hands
  control back to you, `steer` tells the model what the monitor found
- **`--timing <TIMING>`**: `post-iteration` (the default) asks after every iteration of the agent
  loop, `turn-end` once as a turn ends
- **`--model <MODEL>`**: The decision model, by its name (`tev1:0.8b`, `joey-1`) or as `provider/model`; without it the chat's default
- **`--option <OPTION>`**: The answer whose probability is compared: `yes` (the default) or `no`
  on a yes/no question, or one of the `--choice` options
- **`--choice <NAME[=DESCRIPTION]>`**: Make the question a choice; repeat it once per option
- **`--consecutive <N>`**: Checks in a row on the firing side of the threshold before it fires (1
  to 5)
- **`--rearm-below <P>`**: After firing, fire again only once the probability has dropped below
  `P`, which must be under `--threshold`. For a stop monitor it is also what keeps later turns
  going: without it a stop monitor stops every turn in which its answer holds
- **`--rearm-above <P>`**: For a `--below` monitor, the same the other way: re-arm only once the
  probability rises to `P` or above, which must be over `--threshold`
- **`--on-error <POLICY>`**: `notify` (the default) shows a notice, and after three failures in a
  row the monitor is off for the rest of the turn; `pause` stops the turn whenever a check fails
- **`--max-checks <N>`**: At most this many checks per turn (default 50, at most 200)
- **`--subagents`**: Also watch the subagents this chat starts: the monitor is copied onto each of
  them, and onto the ones running when it is saved. Refused on a subagent's own chat with "Only a
  chat that starts subagents can share its monitors with them."
- **`--id <ID>`**, **`--disabled`**: Choose the id, or add the monitor switched off

A direction mixed up is refused before anything is sent: "--rearm-below is for a monitor that
fires at or above its threshold; a --below monitor re-arms with --rearm-above", "--rearm-above is
for a --below monitor; …", "--rearm-above must be over --threshold: …", and "--option on a yes/no
question is `yes` or `no`".

**What `list` prints.** One entry per monitor, its rule first (`P(yes) ≥ 0.85`, or `P(yes) < 0.30`
for a below monitor), then what it does and when, and then what else is set: "re-arms below 0.40"
or "re-arms above 0.60", "stops again while it holds" for a stop monitor with no re-arm level, "an
error pauses the turn", "also watches the subagents this chat starts". A monitor on a subagent's
chat names who set it: "set by the agent of chat 20261106_1", or "from the chat that started this
subagent (20261106_1)" for a copy.

**Removing.** You may remove any monitor, an agent's included, and the message says who set it
("It was set by the agent of chat 20261106_1."). A copy you remove comes back when the parent's
monitors are saved again while this subagent runs, and the message says so.

**What a save checks.** Before anything is stored, the command checks that what the change turns
on can run for this chat: the model is there, takes the question and will load, and the chat's
privacy tier, an institution or a Crew grant does not refuse it. Nothing of the chat is sent
([What a save checks](../agent-loop/decision-models.md#what-a-save-checks)). With a daemon, a 400
or 422 prints the daemon's sentence as it is and never asks for a key. Without one the same check
runs locally, prints "Error: Nothing was saved: …" and exits 1.

**With and without a daemon.** With a reachable daemon the monitors are read and written through
it. A change names where the chat's content goes, so a daemon started with a user-action key
wants the key: when it refuses a change with 403, the command shows its reason and asks for the
key once, without echo, and pressing Enter stops. `--user-action-key-stdin` supplies it without a
prompt. Without a daemon the monitors are read and written in the local session store, under the
same privacy rule as `session decisions` and with no key, whatever kind of daemon the store
belongs to. A daemon with no user-action key (`biorouter serve`) takes a change without the key
too, except to a subagent's chat. Copies onto running subagents are made only with a daemon.

**What a `steer` monitor tells the model.** The note quotes the monitor's name and question as
JSON strings inside a `<decision-monitor>` frame and says they come from the chat's monitor
settings, not from the user, so a question cannot pass itself off as an instruction. The notice
you see when it fires shows the question the model was told, on one line and clipped to 120
characters:

```text
Monitor 'Form reached' fired (P 0.93, threshold 0.50) and told the agent. Its question: "Is the intake form complete?"
```

**Usage:**

```bash
# The chat's monitors
biorouter session monitors 20261104_1 list

# Stop the turn once the agent has reached the consent form, and stay quiet after that
biorouter session monitors 20261104_1 add --name "Form reached" \
  --ask "Has the agent reached the consent form page?" --threshold 0.85 --action stop \
  --rearm-below 0.40

# Stop the turn while the chance that tests pass falls below 0.30, on this chat and its subagents
biorouter session monitors 20261104_1 add --name "Tests failing" \
  --ask "Do the latest results show the tests passing?" --threshold 0.30 --below \
  --action stop --on-error pause --subagents

# Remove it again
biorouter session monitors 20261104_1 remove form-reached
```

### session gates

List a chat's phase gates, or set, remove, pass, skip or retry one. A phase gate asks a decision
model yes/no questions about a phase's hand-off before the phase may complete, and holds every
phase listed after it until it passes. Whoever set a gate (the agent, you, or the workflow the
chat was started from), the agent cannot change, remove or skip it; only you can, here or in the
app. See [Decision gates](../agent-loop/orchestration-phases.md#decision-gates).

**Arguments and subcommands:**

- **`<SESSION_ID>`** (required): The chat whose plan holds the phases
- **`list`** (the default, also with no subcommand): Every phase and its gate
- **`set <PHASE> --ask NAME=QUESTION ...`**: Set or replace a phase's gate. The gate is yours, its
  attempts start over, and a phase its old gate blocked goes back in progress
- **`remove <PHASE>`**: Remove a phase's gate, which releases the phases after it
- **`pass <PHASE>`**, **`skip <PHASE>`**: Pass or skip a gated phase without asking its gate: at
  once, or, while its subagents still work, once they finish and the agent completes it
- **`retry <PHASE>`**: Give a gate its attempts again, so the agent can complete the phase once
  more to ask it

**`set` options:**

- **`--ask <NAME=QUESTION>`** (required, up to 8): One yes/no question the decision model answers
  from the phase's hand-off; every question must pass. The text splits at the first `=`, and the
  name is made into lowercase letters, digits, `_` and `-`
- **`--threshold <P>`**: The P(yes) every question must reach, from 0 to 1 (default 0.80). The
  0.50 floor the agent's gates have does not apply to yours
- **`--attempts <N>`**: Failed evaluations allowed before the phase is blocked, 1 to 5 (default 3)
- **`--model <MODEL>`**: The decision model, by its name (`tev1:0.8b`, `joey-1`) or as `provider/model`; without it the chat's default
- **`--allow-uncalibrated`**: Accept probabilities a model states in words

**Options for every subcommand:**

- **`--format <FORMAT>`**: `text` (the default) or `json`. For `list`, JSON is the plan as
  `GET /sessions/{session_id}/subagents` returns it; for a write, `{message, applied, plan}`
- **`--user-action-key-stdin`**: As for [`session monitors`](#session-monitors)

**What `list` prints.** One entry per phase: its id, title and status, then its gate (the
questions, the threshold, the attempts used, the last result ("not passed last time (lowest
P(yes) 0.42)", never "failed"), whether it is blocked, who set it
and your decision), the model it asks, how many times its attempts were given again, the last
error, what it holds, a "needs you" line when it waits for you, and "your pass stands" or "your
skip stands" on an open phase. A held phase reads "waits for the gate after build", naming the holder by
its id, which is what the subcommands take.

**With and without a daemon.** With a daemon, `list` reads `GET /sessions/{session_id}/subagents`
and the writes go through the phase-gate routes. A 400, 404, 409 or 422 prints the daemon's
sentence alone; a 403 adds the advice about the key and, on a terminal, asks for it once. Without
a daemon the gates are read and written in the local session store, under the privacy rule of
`session monitors`, and a gate's model is checked as the route checks it: "Phase "build"'s gate
cannot be answered in this chat: …. Nothing was changed."

**Usage:**

```bash
# A chat's gates
biorouter session gates 20261106_1

# Your own gate on the research phase, at a threshold of 0.30
biorouter session gates 20261106_1 set research \
  --ask facts="Does the hand-off list two facts about the moon?" --threshold 0.3

# Let a blocked phase through, or give its gate another three tries
biorouter session gates 20261106_1 pass build
biorouter session gates 20261106_1 retry build
```

### session diagnostics [options]

Generate a comprehensive diagnostics bundle for troubleshooting issues with a specific session.

**Options:**

- **`--session-id <session_id>`**: Generate diagnostics for a specific session by ID
- **`-n, --name <name>`**: Generate diagnostics for a specific session by name
- **`--path <path>`**: Generate diagnostics for a specific session by file path (legacy)
- **`-o, --output <file>`**: Save diagnostics bundle to a specific file path (default: `diagnostics_{session_id}.zip`)

An ID or name that names no chat is refused with exit status `1`, and nothing is written.

**What's included:**

- **System Information**: App version, operating system, architecture, the chat's own provider and model, the configured default provider and model, and timestamp
- **Session Data**: Complete conversation messages and history for the specified session, unless the chat is left out (see below)
- **Configuration Files**: Your [configuration files](../configuration/config-file-reference.md) (if they exist)
- **Log Files**: Recent application logs for debugging

**A private chat:** the command asks the same question as [`session export`](#session-export-options). It includes a private chat only when the terminal runs a private model and you approve your computer's own sign-in. Otherwise the ZIP file is still written, without the chat's messages and request logs, and the command says that the chat was left out, why, and how to include it. The same sentence is in `collection-notes.txt` inside the file. A chat that a Crew grant restricts is always left out. Schedules that other private chats made are left out too.

**Usage:**

```bash
# Generate diagnostics for a specific session by ID
biorouter session diagnostics --session-id 20251108_5

# Generate diagnostics for a session by name
biorouter session diagnostics -n my-project-session

# Save diagnostics to a custom location
biorouter session diagnostics --session-id 20251108_5 -o /path/to/my-diagnostics.zip

# Interactive selection (prompts you to choose a session)
biorouter session diagnostics
```

> **Warning.** Unless the chat was left out, a diagnostics bundle contains your session messages as well as system information. If your session includes sensitive data (API keys, personal information, proprietary code), review the contents before sharing publicly.

> **Tip.** Generate diagnostics before reporting bugs to provide technical details that help with faster resolution. The ZIP file can be attached to GitHub issues or shared with support.

### session rename [options]

Rename a saved session. This reads and writes the local session store directly, so it needs no running daemon.

**Options:**

- **`--session-id <session_id>`**: Rename a specific session by ID
- **`-n, --name <name>`**: Rename a specific session by its current name
- **`--path <path>`**: Rename a specific session by file path (legacy)
- **`--new-name <NAME>`** (required): The new name for the session

If you supply no identifier, biorouter prompts you to choose a session. The new name is trimmed, must not be empty, and must be at most 200 characters.

**Usage:**

```bash
# Rename a session by ID
biorouter session rename --session-id 20251108_6 --new-name migration-review

# Rename a session by its current name
biorouter session rename -n old-project --new-name new-project

# Interactive selection (prompts you to choose a session)
biorouter session rename --new-name migration-review
```

### session diverge [options]

Branch a stored conversation into a brand-new session that keeps the history up to the last complete assistant answer. The original session is left untouched. Like `rename`, this works against the local session store and needs no running daemon.

The new session ID is printed to stdout (so it can be captured in a script); the human-readable summary goes to stderr.

**Options:**

- **`--session-id <session_id>`**: Diverge a specific session by ID
- **`-n, --name <name>`**: Diverge a specific session by name
- **`--path <path>`**: Diverge a specific session by file path (legacy)
- **`--branch-name <NAME>`**: Name for the new branched session. Without it, the branch is named after its parent with a `(branch N)` suffix

If you supply no identifier, biorouter prompts you to choose a session.

**Usage:**

```bash
# Branch a session, letting biorouter name the branch
biorouter session diverge --session-id 20251108_6

# Branch a session and name the branch
biorouter session diverge -n migration-review --branch-name try-covering-index

# Resume the branch that was just created
biorouter session --resume --session-id 20251108_7
```

### session declassify

Lower a session's privacy classification from private to public, so it may run on any model. The change is confirmed at the terminal and recorded in the classification ledger. It works by session id, including for sessions no listing shows: subagent runs, `--no-session` runs and terminal sessions. Without a terminal to confirm on, a private session is left unchanged and the command exits with status `2`.

**Usage:**

```bash
biorouter session declassify 20251108_7
```

## Task execution

### run [options]

Execute commands from an instruction file or stdin.

**Input Options:**

- **`-i, --instructions <FILE>`**: Path to instruction file containing commands. Use `-` for stdin
- **`-t, --text <TEXT>`**: Input text to provide to biorouter directly
- **`--system <TEXT>`**: Provide additional system instructions to customize the agent's behavior. The text is added after the system prompt, with `--text`, `--instructions FILE` and `--instructions -` alike. To stand in for the system prompt instead, see [Custom system prompts](../agent-loop/custom-system-prompts.md)
- **`--workflow <WORKFLOW_NAME_OR_PATH> <OPTIONS>`**: Load a custom workflow in current session
- **`--params <KEY=VALUE>`**: Key-value parameters to pass to the workflow file. Can be specified multiple times
- **`--sub-workflow <WORKFLOW>`**: Specify sub-workflows to include alongside the main workflow. Can be specified multiple times

**Session Options:**

- **`-s, --interactive`**: Continue in interactive mode after processing initial input
- **`-n, --name <name>`**: Name for this run session (e.g. `daily-tasks`)
- **`-r, --resume`**: Resume from a previous run
- **`--path <PATH>`**: Path for this run session (e.g. `./playground.jsonl`). Used for legacy file-based session storage.
- **`--no-session`**: Run biorouter commands without creating or storing a session file
- **`--shared-daemon`**: Run the chat through the shared Biorouter daemon. Use this option from your own terminal. From an agent’s shell, it exits with status 2.

**Extension Options:**

- **`--with-extension <COMMAND>`**: Add stdio extensions (can be used multiple times)
- **`--with-streamable-http-extension <URL>`**: Add remote extensions over Streamable HTTP (can be used multiple times)
- **`--with-builtin <name>`**: Add builtin extensions by name (e.g., 'developer' or multiple: 'developer,github')

**Control Options:**

- **`--debug`**: Output complete tool responses, detailed parameter values, and full file paths. An `execute_code` call also shows its script and every argument of each call the script made (see [Code Execution](../extensions/built-in/code-execution.md#what-the-terminal-shows))
- **`--max-tool-repetitions <NUMBER>`**: Maximum number of times the same tool can be called consecutively with identical parameters. Helps prevent infinite loops
- **`--max-turns <NUMBER>`**: Maximum number of turns allowed without user input (`0` means Unlimited, the default)
- **`BIOROUTER_RUN_EFFORT`** (environment variable): The reasoning effort for a run without `--interactive`, by the names `/effort` takes (`quick`, `normal`, `deep`, or `low`, `medium`, `high`). Unset, the run uses the session's effort, Normal by default. A value that names no effort prints a warning and is ignored. With `--interactive` it is ignored; use `/effort` there
- **`--require-file <PATH>`**: Require `PATH` to be a non-empty regular file when the run ends. Can be specified multiple times. While a required file is missing, empty or not a regular file, the agent is sent back to work with an instruction to write it, up to `BIOROUTER_DONE_GATE_MAX_ITERATIONS` times (default `3`). A run that still ends without it exits with status `4` and lists it in `missing_files`. A relative `PATH` resolves against the session's working directory, and a symbolic link to a non-empty file counts. Only `run` takes it, and not with `--interactive` or `--shared-daemon`. Nothing checks what the file contains
- **`--explain`**: Show a workflow's title, description, and parameters, and a "Supervision:" section when it declares monitors or a phase plan. It first runs the same checks `run` and an import run, so a workflow `run` would refuse is refused here too, with the same sentence after "This workflow would not start: ". `run` prints that sentence as it is, without a "Template rendering failed:" prefix. See [What `--explain` prints](#what---explain-prints)
- **`--render-workflow`**: Print the rendered workflow instead of running it
- **`-q, --quiet`**: Quiet mode. Suppress non-response output, printing only the model response to stdout
- **`--output-format <FORMAT>`**: Output format (`text`, `json`, or `stream-json`). Default is `text`. Use JSON structured output for automation and scripting: `json` for results after completion, `stream-json` for events as they occur. A run without `--interactive` tells the model that nobody can answer or approve and that its turn ends at a reply without a tool call; only `text` output also tells it to keep replies short for a terminal. See [What a non-interactive run is told](../agent-loop/custom-system-prompts.md#what-a-non-interactive-run-is-told)
- **`--provider`**: Specify the provider to use for this session (overrides environment variable)
- **`--model`**: Specify the model to use for this session (overrides environment variable)

#### What `--explain` prints

The Supervision section names each decision model by its alias and
where it runs (`joey-1 · Baseten`, `tev1:0.8b · this computer`), or "the chat's default decision
model" when the workflow names none. It has the default decision model, one line per monitor
saying when it is checked, which model it asks and its question, when it fires, what it does and
what an error does, the phase plan, and one line per gate:

```text
   - Monitor 'Reached ten': after each iteration, asks joey-1 · Baseten "Has the agent already echoed 10 or a larger number?"; when P(yes) ≥ 0.70, it stops the turn (stops again while it holds); an error pauses the turn
   - Phase plan "Count plan": 2 phases: count, check
   - Phase "check" gate: 1 question, each must reach P(yes) ≥ 0.80 before the phase completes, 2 attempts; asked of joey-1 · Baseten
```

Two notes close the section: these apply once, to the new chat, before its first message, and a
monitor's decision model reads the newest messages of that chat; and "Each decision model is
checked when the run starts: that it is installed or reachable, and that the chat may use it."
`--explain` checks the file's structure, not the models.

**A workflow's monitors and phase plan.** A workflow that declares `decision_settings` or an
`orchestration_plan` ([the workflow schema reference](../workflows/workflow-schema-reference.md#supervision-decision_settings-and-orchestration_plan))
applies them once, to the new chat the run makes, before its first message. When they cannot be
applied (a decision model the chat may not use, a plan outside the Autonomous approval mode, a
block that is malformed), the run prints "The workflow was not started: " and the reason, removes
the chat it made, and exits 1. With `--resume` on a chat that already has messages, nothing is
applied again, and one line says which case it is: "This chat already has messages. The monitors
and phase plan this workflow declares were applied when the chat started and are not applied
again, so the chat keeps them as they are now." when this workflow seeded it, or "This chat
already has messages, so the monitors and phase plan this workflow declares were not applied to
it. Run the workflow in a new chat to get them." otherwise. With `--resume` on a chat that has no
messages yet but that another workflow already set up, nothing is applied either, and the line
reads "Another workflow already gave this chat its monitors and phase plan before its first
message, so the ones this workflow declares were not applied to it. Run the workflow in a new chat
to get them." Resuming such a chat with the workflow that set it up says nothing. The run then goes
on.

**Exit status.** `run` exits with one of these, so a script can tell them apart:

| Status | Meaning |
|---|---|
| 0 | The run finished, including a run whose phase plan still has phases pending |
| 1 | A failure, such as a workflow that was not started |
| 2 | The command needs a terminal it does not have |
| 3 | The run ended short of its work: a monitor stopped the turn, the plan ended with a phase its gate holds (its last check did not pass) or a phase left blocked, or a limit stopped the turn (`--max-turns`, `BIOROUTER_MAX_TOOL_CALLS`, the stall stop, the per-reply budget or a usage limit) |
| 4 | The run ended without a file it was given with `--require-file`, whatever ended its turn |
| 5 | The run finished, but its session store ran out of space and some of its rows were never saved, so the stored chat is incomplete |
| 70 and up | A turn that aborted: 70 a provider failure, 75 a provider that refused the credentials, 76 a tool loop, 77 a worker that never answered, 78 a session store failure, 79 to 81 a provider reply that could not be completed |

When more than one applies, the status is the first that applies in this order: an abort (70 and
up), then `4`, then `3`, then `5`. Every line that applies is still printed on stderr, and every
field below is still in the output.

On status 3, one line on stderr says what stopped the run and how to carry the chat on, with no
"Error:" before it, because nothing failed:

```text
Monitor 'Form reached' stopped this run (exit status 3). To carry on, send the chat a message: biorouter run --resume --session-id 20261110_5 --text "<message>", or open it with biorouter session --resume --session-id 20261110_5.
This run ended with phase "verify" held by its gate, which did not pass (exit status 3). See the gates with biorouter session gates 20261110_5. To carry on, …
```

A limit stop prints a line of the same kind, naming the limit:

```text
This run stopped at its limit of 40 actions without user input (--max-turns or BIOROUTER_MAX_TURNS), not because the work was done (stop reason turn_limit, exit status 3). To carry on, …
```

A `--no-session` run has no chat to carry on and says so. Only `biorouter run` exits 3 for this:
the debug chat for a failed extension and `biorouter bench` treat such a turn as completed.

**Approvals in a run without `-s`.** Nobody can answer an approval in such a run, so a call that
needs one is not run and no prompt is shown. The output has one line naming the tool, and the
model is told that nobody could be asked and nobody declined, and to carry on with a call that
does not need approval. To approve calls yourself, run with `-s` in a terminal. See
[When nobody can be asked](../security/permission-modes.md#when-nobody-can-be-asked).

**Jobs still running at the end.** When a run without `-s` ends while a background job its chat
started is still running, stderr gets one line for each such job, such as `job-3 (build) is still
running; it was left running` for a shell job, which keeps running after the run, or a line saying
a background tool job stops when the run exits, and the exit status is the same as it would be
without them.

**How the run ended.** With `--output-format stream-json`, the last line is the `complete` event;
with `--output-format json`, the document's `metadata`. Both carry these fields beside
`total_tokens` (and `status` in `json`):

| Field | Meaning |
|---|---|
| `stop_reason` | Why the turn ended: `end_turn`, `turn_limit`, `tool_call_limit`, `stall_stop`, `budget_stop`, `usage_limit_stop`, `monitor_stop`, `aborted` or `cancelled`. The abort's own code stays in the `aborted` event and in `metadata.error` |
| `actions` | Model requests the turn made, length continuations included. Provider retries and side requests (a title, a summary, a compaction) are not counted |
| `tool_calls` | Tool calls the turn dispatched |
| `wall_s` | Seconds from the start of the turn to its final output |
| `missing_files` | Only with `--require-file`: each required file the run ended without, as `{"path": …, "reason": …}`, where the reason is `does not exist`, `is empty`, `is not a regular file` or `could not be read`. Empty when every file was there |
| `store_degraded`, `unsaved_rows` | Only when the session store ran out of space during the run: `true`, and how many rows were still not saved at the end |

`metadata.status` keeps its meaning: `failed` only for a turn that aborted. A run a limit stopped
still says `completed`, and `stop_reason` and the exit status say why it stopped. Every
stream-json line also carries `ts`, the time it was written in milliseconds since the Unix epoch,
so a tool call's duration is the gap between its request line and its response line.

**When the session store runs out of space.** A store write that fails because the disk or the
database is full (SQLite `SQLITE_FULL` or `SQLITE_IOERR`, or a full file system) no longer ends a
`biorouter run` with status `78`. The run prints one warning on stderr, keeps the rows it could
not save in memory, and goes on to finish its answer. Before each later write it tries again to
save them, oldest first, so a later row is never stored ahead of an earlier one, and it tries once
more at the end. If space came back, everything is saved and the run exits as it would have;
`store_degraded` is `true` and `unsaved_rows` is `0`. If rows are still unsaved at the end, it
exits with status `5`, and resuming the chat will not show everything the run did. Other store
errors still end the run with `78`, and so does a full store when a usage limit applies to the
chat (an unrecorded request would hide spend from the limit), when more than 4096 rows or 64 MiB
would wait, or when the turn needs to rewrite its history (a compaction) while rows still wait.
Only a headless `run` behaves this way: interactive sessions, `biorouter session`, `biorouter
bench`, the desktop app and subagents keep failing on the first store error.

**Usage:**

```bash
# Run from instruction file
biorouter run --instructions plan.md

# Load a workflow with a prompt that biorouter executes and then exits  
biorouter run --workflow workflow.yaml

# Load a workflow and stay in an interactive session
biorouter run --workflow workflow.yaml --interactive

# Load a workflow in debug mode
biorouter run --workflow workflow.yaml --debug

# Show workflow details
biorouter run --workflow workflow.yaml --explain

# Run a workflow with parameters
biorouter run --workflow workflow.yaml --params environment=production --params region=us-west-2

# Run instructions from a file without session storage
biorouter run --no-session -i instructions.txt

# Run with a specified provider and model
biorouter run --provider anthropic --model claude-sonnet-5 -t "initial prompt"

# Run with limited turns before prompting user
biorouter run --workflow workflow.yaml --max-turns 10
```

### decide [options]

Ask a decision model one typed question about a text. A decision model answers with a typed
answer (yes or no, one of named options, or a level of a score) and the probability of every
outcome, in tens of milliseconds, instead of writing text. The command prints a probability bar
per outcome, the answer and its probability, whether the probabilities are calibrated, the model
and the latency.

**Options:**

- **`--ask <QUESTION>`** (required): The question to ask about the text
- **`--model <MODEL>`**: The decision model, by its name (`tev1:0.8b`, `joey-1`) or as
  `provider/model`, as `biorouter models decision list` shows them. Without it the model is the chat's default decision model (with `--session`), else
  `BIOROUTER_DECISION_MODEL` (or `BIOROUTER_DECISION_PROVIDER`), else the first model in the list
  that may read the text: local first, `tev1:0.8b` first among the Ollama models, never a copy
  Ollama cannot load. The model is chosen once, before anything is sent, and used for every
  request of the run. A bare name must belong to exactly one listed model; an unknown one is refused with `<name> is not a decision model this computer offers (it offers …)` and how to name one, and a name two models share is refused with each `provider/model` spelling. A `provider/model` that nothing lists is kept as written. A `BIOROUTER_DECISION_MODEL` that names
  no provider (and no `BIOROUTER_DECISION_PROVIDER` beside it) is not used, and a warning on
  stderr says so and how to write it
- **`--choice <NAME[=DESCRIPTION]>`**: Makes the question a choice; repeat it once per option (2
  to 26). The model reads the description, and the answer is the name
- **`--levels <LEVEL,LEVEL,...>`**: Makes the question a score with 1 to 10 levels, lowest first
- **`--threshold <P>`**: Pass when the probability of the wanted answer is at least `P` (0 to 1)
- **`--threshold-on <ANSWER>`**: What the threshold is on: `yes` (the default) or `no` for a
  yes/no question, an option name for a choice, or a level (its text, or its number from 0) for a
  score, which then counts that level and every level above it
- **`--text <TEXT>`**: The text to decide on. Without it, and without `--batch`, the text is read
  from stdin
- **`--batch <DIR>`**: Decide once per file in the directory (not recursive, hidden files
  skipped, in name order), several at a time, and print one row per file and a summary
- **`--session <SESSION_ID>`**: Record the decision in that chat's decision log
- **`--name <NAME>`**: The question's name in the log and the JSON (default `question`)
- **`--json`**: Print JSON instead of text

**What it prints.** For one text:

```text
Does this note state the patient has multiple sclerosis?
▸ yes  ███████████████████▋░░░░  0.82
  no   ████▍░░░░░░░░░░░░░░░░░░░  0.18
Answer: yes  p 0.82  calibrated  ollama_decision/tev1:0.8b  22 ms
Threshold: P(yes) 0.82 ≥ 0.80, passed
```

The Answer line names the model as `provider/model`, a Baseten one by its alias
(`baseten_decision/joey-1`), the same name the stderr lines below and `models decision list`
use; `--json` keeps Baseten's slug in the decision's `model`.

`calibrated` means the probabilities are the model's own distribution, or token probabilities
that covered at least 90% of the probability. `uncalibrated` says where the number came from
instead, for example a number the model wrote. Either way these are model probabilities that have
not been validated on your data, and a line on stderr says so. With `--batch`, one row per file
shows the answer, its probability, a short bar and whether it passed the threshold. The last
lines give the count of each answer, how many passed, how many failed with an error, and each
error in full. A file over 4 MiB, an empty file, or one that is not UTF-8 text is reported as an
error row and not sent. So is a text too large for the model's window; split it and ask again.

**On stderr.** Besides the line on probabilities, a run can print these:

```text
warning: <model> is hosted outside your institution (public tier). Do not send it private or patient data.
note: this chat is not private, so the text you send is kept in its decision history, where public chats can read it. For private text, leave out --session or name a private chat.
usage: 2 requests on baseten_decision/mammoth-1: 1,200,000 input and 3 output tokens, about $0.12. Without --session this is not recorded in Biorouter's usage.
```

- `warning:` comes before anything is sent, when the model is hosted outside your institution.
  It is left out for a private chat with privacy tiers on, which refuses such a model anyway.
- `note:` comes before anything is sent, with `--session` naming a chat that is not private and
  privacy tiers on.
- `usage:` comes after a run without `--session`, because nothing in Biorouter records that run.
  A local model has no price, so its line gives tokens only, and a run whose model reported no
  usage prints none. A run with `--session` is counted in [`usage`](#usage-options) instead.
- With `--session`, a run whose decision requests are still in flight when it ends waits up to
  30 seconds for them, so their rows are stored and their usage counted, and says so: "waiting up
  to 30 s for 2 decision request(s) that answered late, so their usage is counted". One still out
  after that is named: "note: 1 decision request(s) had not answered when this run ended; if the
  provider bills them, Biorouter does not count it." Nothing is printed when none is in flight.
  `biorouter session` and `biorouter run` wait the same way when they end, before the SessionEnd
  hooks, and Ctrl-C stops their wait.

**Privacy.** With `--session`, the chat's privacy tier decides which decision models may read the
text, exactly as it does for the agent: a private chat never reaches a model hosted outside your
institution, and the refusal comes before anything is sent. Its advice follows where the model
came from: a model you named with `--model`, or the chat's own default, is refused with "Name a
private decision model (`biorouter models decision list` shows them), or start this work in a
public chat.", and one the configured default chose with "Set BIOROUTER_DECISION_MODEL to a
private model". A refusal the terminal prints names this command, never the agent's
`decision_models` tool. The text is yours, not the chat's, and
it is kept in the chat's decision history at the chat's reach, which is why a chat that is not
private gets the note above. Without `--session` there is no chat to protect and nothing is
logged. When the model the command resolved is hosted outside your institution (Baseten's are),
one line on stderr names it before the text is sent, so you can stop if the text is private.
Because the model is chosen once, a long `--batch` never moves from a local model to a hosted one
partway: if the chosen model goes away, the run fails.

The question types and their limits descend from Albert Lee's System One prototype in PR #469.

**Usage:**

```bash
# Ask a yes/no question about a note
biorouter decide --model ollama_decision/tev1:0.8b --ask "Is an EDSS score stated?" < note.txt

# A choice, with a threshold on one option
biorouter decide --ask "Which MS course is described?" \
  --choice rrms="Relapsing-remitting" --choice spms="Secondary progressive" \
  --choice ppms="Primary progressive" --choice none="Not stated" \
  --threshold 0.8 --threshold-on rrms --text "Neuro f/u. 34F, RRMS dx 2019."

# One decision per note in a directory, with a summary table. For a screen, a choice with the
# abbreviations spelled out, a meaning for each answer and a threshold near 0.5 keeps true cases
biorouter decide --ask "Does this note state the patient has multiple sclerosis (MS, RRMS, SPMS or PPMS)?" \
  --choice yes="The patient has multiple sclerosis (MS, RRMS, SPMS or PPMS)." \
  --choice no="The patient does not have multiple sclerosis." \
  --threshold 0.5 --threshold-on yes --batch notes/

# Record the decision in a chat's decision log, as JSON
biorouter decide --session 20261104_1 --ask "Is the form complete?" --json < form.txt
```

### bench

Used to evaluate system-configuration across a range of practical tasks.

**Usage:**

```bash
biorouter bench ...etc.
```

### workflow

Used to validate workflow files, manage workflow sharing, list available workflows, and open workflows in biorouter desktop.

**Commands:**

- **`deeplink <WORKFLOW_NAME>`**: Generate a shareable link for a workflow file
  - **`-p, --param <KEY=VALUE>`**: Pre-fill workflow parameter (can be specified multiple times)
- **`list [OPTIONS]`**: List all available workflows from local directories and configured GitHub repositories
  - **`--format <FORMAT>`**: Output format (`text` or `json`). Default is `text`
  - **`-v, --verbose`**: Show verbose information including workflow titles and full file paths
- **`open <WORKFLOW_NAME>`**: Open a workflow file directly in biorouter desktop
  - **`-p, --param <KEY=VALUE>`**: Pre-fill workflow parameter (can be specified multiple times)
- **`validate <WORKFLOW_NAME>`**: Validate a workflow file

**Usage:**

```bash
# Generate a shareable link
biorouter workflow deeplink my-workflow.yaml

# Generate a deeplink and provide parameter values
biorouter workflow deeplink my-workflow.yaml -p environment=production -p region=us-west-2

# List all available workflows
biorouter workflow list

# List workflows with detailed information
biorouter workflow list --verbose

# List workflows in JSON format for automation
biorouter workflow list --format json

# Open a workflow in biorouter desktop
biorouter workflow open my-workflow.yaml

# Open a workflow by name
biorouter workflow open my-workflow

# Open a workflow and provide parameter value
biorouter workflow open my-workflow --param name=myproject

# Validate a workflow file
biorouter workflow validate my-workflow.yaml

# Get help about workflow commands
biorouter workflow help
```

### schedule

Automate workflows by running them on a [schedule](../workflows/creating-and-sharing-workflows.md#schedule-a-workflow).

**Commands:**

- `add <OPTIONS>`: Create a new scheduled job. Copies the current version of the workflow to the `scheduled_workflows` directory in Biorouter's data directory
- `list`: View all scheduled jobs
- `remove`: Delete a scheduled job
- `sessions`: List sessions created by a scheduled workflow
- `run-now`: Run a scheduled workflow immediately
- `cron-help`: Show cron expression examples and help

**Options:**

- `--schedule-id <NAME>`: A unique ID for the scheduled job (e.g. `daily-report`)
- `--cron "* * * * * *"`: Specifies when a job should run using a [cron expression](https://en.wikipedia.org/wiki/Cron#Cron_expression)
- `--workflow-source <PATH>`: Path to the workflow YAML file
- `-l, --limit <NUMBER>`: Max number of sessions to display when using the `sessions` command

**Usage:**

```bash
biorouter schedule <COMMAND>

# Add a new scheduled workflow which runs every day at 9 AM
biorouter schedule add --schedule-id daily-report --cron "0 0 9 * * *" --workflow-source ./workflows/daily-report.yaml

# List all scheduled jobs
biorouter schedule list

# List the 10 most recent biorouter sessions created by a scheduled job
biorouter schedule sessions --schedule-id daily-report -l 10

# Run a workflow immediately
biorouter schedule run-now --schedule-id daily-report

# Remove a scheduled job
biorouter schedule remove --schedule-id daily-report
```

**Which process makes the change.** `add`, `remove`, `list` and `run-now` go to a running daemon when this terminal can reach one. They find it the way `session send` does: `BIOROUTER_SERVER__SECRET_KEY` and `BIOROUTER_PORT` (default 3000) from this shell, and a daemon answering there. That daemon then makes the change itself, so the schedule is live, listed and deletable in the app at once, and `run-now` runs inside the daemon, where the app's Stop button can reach it. A daemon that rejects the key is reported as an error. The command does not fall back to editing the file behind the daemon's back.

When no daemon can be reached, the command writes `schedule.json` in Biorouter's data directory itself and says so. For example:

```text
No running Biorouter could be reached from this terminal (no daemon answered on 127.0.0.1:3000), so the job was written to the schedule file directly. A Biorouter that is already running — the desktop app included — picks it up from that file within 60 seconds; if none is running, it first runs the next time Biorouter starts.
```

This is always the case next to the desktop app. The app's own daemon uses a random port and a new secret every launch, so a terminal cannot reach it. It is also always the case in an agent's shell, because the daemon's secret is never passed to a tool. A running Biorouter polls the file and usually picks up the change within a couple of seconds, but the promise is 60. `sessions` reads the session store directly and never needs a daemon.

**A change made in the file needs a person.** A scheduled job is a standing unattended agent run, so `add`, `remove` and `run-now` print what will happen and ask for confirmation before writing the file — and refuse, with exit 2 and nothing written, when stdin and stderr are not both terminals. There is no `--yes`: a flag that skipped the question would be a flag an agent could pass. `list` and `sessions` only read, and ask nothing. To make the change from a script, reach a daemon instead: with `BIOROUTER_SERVER__SECRET_KEY` and `BIOROUTER_PORT` pointing at a running one, the daemon makes the change and no terminal is involved.

### mcp

Run a bundled Model Context Protocol (MCP) server as a subprocess over stdio. Use `biorouter mcp --help` to list the names this version accepts.

- `a2ui` ([interactive answers and figures](../extensions/built-in/auto-visualiser.md), formerly `autovisualiser`)
- `computercontroller` (the config key whose display name is "Biorouter Copilot"; the key kept its original spelling so existing configs and command lines keep working)
- `webdocuments` (the config key whose display name is "Web & Documents")
- `developer` (Developer)
- `memory` (Memory)

**Usage:**

```bash
biorouter mcp developer
```

### tool list | show | call

Run these commands inside an agent’s foreground shell in a chat served by a local Biorouter daemon. Use `list` to see the tools available to this chat. The list can include tools from enabled extensions, knowledge tools, Web & Documents, and Chat Recall. Tools that control the chat, the workspace, or the computer stay in the chat.

| Command | Output |
|---|---|
| `biorouter tool list` | Available tool names and short descriptions |
| `biorouter tool show NAME` | The named tool’s JSON input schema |
| `biorouter tool call NAME [--args JSON \| --args-file PATH] [--json]` | The tool’s text result. Add `--json` for the full result object. |

Use the exact name shown by `list`. Pass one JSON object with `--args`, `--args-file`, or stdin. If you omit all input, the command sends an empty object.

The chat’s permissions and privacy limits apply. If the call needs approval, folder access, or an answer, run the tool directly in the chat. The shell call returns without prompting. Calls run one at a time for up to 270 seconds and remain available only while the foreground shell command is active. They have no separate transcript or usage entry and do not count toward the turn’s tool-call limit.

The exit status is 0 for success, 1 for an error or a refusal, and 2 when this shell cannot access the chat’s tools. Background shell jobs and daemons listening on a network interface do not offer these commands.

### acp

Launch Biorouter as an Agent Client Protocol (ACP) server. The client normally starts the process, exchanges newline-delimited JSON-RPC over stdio and closes it when done.

```bash
biorouter acp                              # default profile extensions
biorouter acp --with-builtin developer     # add a named builtin
biorouter acp --only-extensions developer,todo  # only these of the enabled extensions
biorouter acp --extensions client-only     # use the client's MCP servers only
```

- `--extensions profile` (default over stdio) loads enabled profile extensions. Supply additional builtin names as a comma-separated list with `--with-builtin`.
- `--only-extensions NAMES` loads only the listed ones of your enabled extensions, comma-separated. Built-in capabilities such as `workspace` and `skills` count too. The agent cannot add one that is not listed. An empty value loads none, and an unknown name stops the launch. `/loop` and `/schedule` are not available, because a scheduled run loads all enabled extensions. It conflicts with `--with-builtin` and `--ws`.
- `--extensions client-only` skips profile extensions. Supply the full MCP server list on each `session/new` and `session/load`. An empty list requests no tools. `/loop` and `/schedule` are not available. This mode conflicts with `--only-extensions`, `--with-builtin` and `--ws`.
- `--ws [ADDR]` selects the separate WebSocket transport (default address `127.0.0.1:11577`). WebSocket restrictions still apply, including the ban on client-supplied stdio MCP servers.

See the [ACP v1 stdio contract](../integrations/acp.md) for request examples, capability checks and migration guidance.

Editors that connect over ACP do not send audio, so there is no microphone button in their chat. To dictate with Biorouter's speech model and dictionary, use Dictate to clipboard in the Biorouter app, or run `biorouter dictate --copy` in a terminal, then paste. Your system's own dictation also works, without your Biorouter dictionary.

ACP editors can show the `/dictate` command. It explains the clipboard route without starting a model turn. The Jupyter AI persona does not show this command because dictation is not offered there.

## Extensions, skills, and knowledge

### extension

Install and manage extensions. Alias: `ext`.

**Subcommands:**

- **`install <PATH>`**: Install an extension from a `.brxt` bundle. `--env <KEY=VALUE>` sets a plain environment variable and `--secret <KEY=VALUE>` a secret one (repeatable). A secret passed this way is visible to `ps`, so prefer the interactive prompt, or `--secret-stdin` to read `KEY=VALUE` lines from stdin in an unattended run. `--no-enable` installs without enabling
- **`list`**: List configured extensions
- **`configure <NAME>`**: Configure an installed extension's credentials
- **`remove <NAME>`**: Remove a configured extension

**Usage:**

```bash
biorouter extension install ./SPOKEAgent.brxt
biorouter ext list
biorouter ext configure SPOKEAgent
```

### skill

Install and manage skills.

**Subcommands:**

- **`install <SOURCE>`**: Install a skill or skill package from a `.zip` or a repository URL. `--force` replaces one already installed; `--as <bundle|individual>` answers the question a source that could be either one package or several separate skills raises
- **`list`**: List installed skills and their enabled state, with the version and update state of each one installed from BAAM. `--backups` also lists the copies kept when a BAAM skill was updated, switched or restored
- **`update [IDS]...`**: Check BAAM for updates and apply the clean ones at once. A skill you changed, or one whose update failed, is listed and asked about, defaulting to no; a copy of your version is kept when it is replaced. With ids (skill folder names), only those are reviewed. Skills installed from anywhere else are never touched
  - `--check`: Report only and change nothing. The exit code is not zero when an update failed
  - `-y`, `--yes`: Answer yes for every waiting skill
  - `--stop <ID>` / `--resume <ID>`: Stop or resume one skill's automatic updates
  - `--restore <ID>`: Put back a kept copy of a skill and stop its automatic updates. The newest copy, unless `--backup <NAME>` names one
  - `--delete-backups <ID>`: Delete a skill's kept copies, or only the one `--backup <NAME>` names. The skill itself is not touched
  - `--history`: Print the update history, newest first, for the named skills if any
- **`enable <NAME>`** / **`disable <NAME>`**: Turn a skill on or off without removing it. `<NAME>` is a skill name, a bundle name, or a slug as `skill list` shows it
- **`remove <NAME>`**: Remove an installed skill

**Usage:**

```bash
biorouter skill install https://github.com/BaranziniLab/biorouter-skills
biorouter skill list --backups
biorouter skill update --check
biorouter skill update --restore r-scripting
biorouter skill disable code-review
```

### knowledge

Manage personal knowledge bases. Alias: `kb`.

**Subcommands:**

- **`list`**: List knowledge bases
- **`active`**: Show or set the primary base, which is the write target when no `--kb` is given. `--set <ID>` makes a base primary (it must not be hidden), `--clear` clears it, `--inherit` drops this scope's preference, and `--session <ID>` acts on one chat's primary instead of the machine-wide one
- **`create <ID>`**: Create a base with a kebab-case id. `--name <NAME>` and `--color <HEX>` are optional
- **`ingest`**: Ingest a source into a base. One of `--url`, `--file` or `--text`, with an optional `--kb <ID>`, `--focus <HINTS>`, `--provider` and `--model`
- **`ingest-conversation`**: Digest chat history into a base
- **`lint`**: Lint a base
- **`query <QUESTION>`**: Ask a base a question. `--save` persists the answer as a knowledge page
- **`hide`** / **`unhide`**: Hide a base from the agent, or bring it back

**Usage:**

```bash
biorouter kb create ms-genetics --name "MS genetics"
biorouter kb active --set ms-genetics
biorouter kb ingest --url https://example.org/paper
biorouter kb query "what is known about HLA-DRB1*15:01?"
```

### apps

List, open, and serve the Biorouter applications built by Application Drafter. Applications open in a real browser; there is no in-terminal rendering.

**Subcommands:**

- **`list`**: List installed Biorouter applications. `--json` prints them as JSON
- **`open <ID>`**: Open an application in your default browser. A daemon this command starts keeps running after it returns, so the application stays open
- **`serve <ID>`**: Serve an application in the foreground until `Ctrl-C`, then stop the daemon it started. When a daemon it can use is already running, it prints a link and returns instead

**Which daemon they use.** When this profile's shared daemon is running (the one the desktop app and `biorouter crew` use), both commands open the app there and start nothing. They reach it the way every `crew` command does, and send the browser to that daemon's own address. `serve` then prints the link and returns, because that daemon keeps running on its own. A shared daemon they cannot use, for example one an older Biorouter started, is passed over with a line saying why. A port you name in `BIOROUTER_PORT` keeps its meaning: with `BIOROUTER_PORT=8080` set, the shared daemon is used only if it listens on port 8080, and otherwise the commands work on port 8080 as described below. (`BIOROUTER_PORT=0` names no port.)

From an agent’s shell, these commands can skip the shared daemon with a message and use the local launch path below.

Otherwise they look for a `biorouterd` from the configured port (`BIOROUTER_PORT`, default 3000) up, and start one on the first free port. Only a server whose `/status` answers `ok` counts as a Biorouter daemon; a port held by anything else, such as a web development server, is passed over for the next one, up to six ports. A daemon only opens an app for a caller holding its secret key, so they use a running daemon only when they know its key: a daemon `apps open` or `apps serve` started (they record its key in a file only your account can read), or one whose key `BIOROUTER_SERVER__SECRET_KEY` names. Any other daemon on the configured port, such as one you started by hand, is refused with a message saying so; set `BIOROUTER_SERVER__SECRET_KEY` to its key, or set `BIOROUTER_PORT` to a free port so the command starts its own. On Windows, the daemon `open` leaves running has no console of its own, so pressing `Ctrl-C` at that prompt later, or closing the window, does not stop it.

**The link opens the application once.** The address is `http://127.0.0.1:<port>/apps/<id>/?t=<token>`. It works once and for five minutes: opening it gives that browser the app, and the plain `http://127.0.0.1:<port>/apps/<id>/` address keeps working in that browser until the daemon stops or the browser is closed. `open` never hands the link to a command line, where other accounts on the machine could read it and use it first. It writes the link into a page only your account can read and opens that page. It also prints the link, for a browser that cannot open the page (a snap packaged browser cannot read hidden folders).

For another link, run `apps open` again. While `apps serve` is running, run `apps open <ID>` (or a second `apps serve <ID>`) in another terminal; it mints a new link on the same daemon. A browser that follows a spent or expired link sees a page that says how to open the app again.

**Usage:**

```bash
biorouter apps list
biorouter apps open cohort-explorer

# Serve in the foreground; open the printed link in a browser
biorouter apps serve cohort-explorer

# Another link while that serve runs, from a second terminal
biorouter apps open cohort-explorer
```

## Project management

### project

Start working on your last project or create a new one.

**Alias**: `p`

**Usage:**

```bash
biorouter project
```

### projects

Choose one of your projects to start working on.

**Alias**: `ps`

**Usage:**

```bash
biorouter projects
```

Both `project` and `projects` are interactive and need a terminal. Without one
they exit with status `2` and point at the scriptable equivalent,
`biorouter run --resume --session-id <id> --text "<prompt>"`.

## Interface

### serve

Run Biorouter and reach it from a browser. `serve` starts the `biorouterd` daemon, points it at the built interface, and prints the URL to open — the same interface the desktop app shows, served on one origin with no proxy in the path.

**Alias**: `headless` — the name the retired standalone binary was known by, kept so older instructions still work.

**Options:**

- **`--host <HOST>`**: Address to bind. Anything reachable from another machine requires a token. Default is `127.0.0.1`
- **`-p, --port <PORT>`**: Port to listen on. Default is `8765` — deliberately not `3000`, which is `biorouterd`'s own default
- **`--token <TOKEN>`**: Use this access token instead of generating a fresh one. The flag stays on the command line while `serve` runs, where other accounts on the machine can read it, so `serve` prints a note saying so. To keep a token private, set `BIOROUTER_BROWSER_TOKEN` in the environment instead
- **`--no-token`**: Serve without an access token. Refused for a non-loopback bind, and cannot be combined with `--token`
- **`--print-url`**: Print the address with its access token wherever the output goes. Without it the token is printed only when it was made for this launch and the output is a terminal. When the output is not a terminal, `serve` prints a note that the token will be kept wherever the output goes
- **`--no-dictation-install`**: Stop browsers on this daemon from installing speech models. The host can still run `biorouter dictation install`. `BIOROUTER_DICTATION_BROWSER_INSTALL=false` and managed policy also stop browser installs
- **`--web-dir <DIR>`**: Directory holding the built interface. Takes precedence over `BIOROUTER_SERVE_UI`; whichever of the two is used must contain an `index.html`, or `serve` refuses to start. Located automatically when neither is set
- **`--public-url <URL>`**: The `https://` address a reverse proxy serves the interface at, path prefix included, for example `https://hub.example.org/user/me/proxy/8765/`. The proxy must strip the prefix. It is printed as the address to open, with the access token only as `--print-url` describes, and admitted by the live views' origin check. Takes precedence over `BIOROUTER_PUBLIC_URL`
- **`--computer-use-approval`**: Interactively set a Biorouter Copilot approval key for the browser session. Requires a terminal
- **`--folder-access-approval`**: Interactively set a folder-access approval key, a separate key for external-folder decisions in the browser. Requires a terminal
- **`--open`**: Open a browser once the server is ready. The browser is handed a page only your account can read, which carries the address, and never the address itself: the address holds the access token, and a browser's command line can be read by other accounts on the machine. The page is removed two minutes later, or when `serve` stops
- **`--allow-public-decision-models`**: Let a person in the browser make a new chat public by choosing a public decision model (such as one on Baseten) before its first message. Without it, this server refuses such a choice, because it cannot tell a person from a program holding its secret ([SD-16](../deployment/serve-decisions.md#sd-16-a-keyless-daemon-makes-no-chat-public-by-a-decision-model-unless-its-operator-allows-it))

**Usage:**

```bash
# Serve on this machine only, and open a browser
biorouter serve --open

# Serve on a different port
biorouter serve --port 9000

# Reach it from another machine on the network — a token is mandatory here
biorouter serve --host 0.0.0.0

# Reuse one address across restarts, for a bookmark or a service unit
BIOROUTER_BROWSER_TOKEN="$(openssl rand -hex 32)" biorouter serve --host 0.0.0.0

# Show the address of the serve running for this account, token included
biorouter serve url --port 9000
```

**`serve url [--port <PORT>]`**: Print the address, access token included, of the `serve` this
account runs on that port (default `8765`). `serve` keeps it in a file only this account can read,
and removes it when it stops. It takes no other option of `serve`.

The URL carries an access token as `?t=<token>`, minted per launch unless `--token` or
`BIOROUTER_BROWSER_TOKEN` names one. The banner prints the token only for a token minted for this
launch when its output is a terminal, or with `--print-url`. Anywhere else, such as a service's
journal, it prints the address without the token and says to run `biorouter serve url`. Opening it exchanges the token for a session cookie and answers a short page that moves on to the interface, so the token leaves the address bar. It is not used up, and opens the interface again for anyone who has it until the daemon stops. Use `Ctrl+C` to stop the server, or send `serve` `SIGTERM` (`kill <pid>`); either way it stops the daemon it started and frees the port.

> **Note.** A browser session cannot move an open chat to another model, and a program that holds only the daemon's secret (such as an agent in a chat) cannot change the provider. The person in the served page can choose, add and edit the host's providers and default model, including on the first page when nothing is configured yet, but only over an `https` address or on the serving machine itself, and not with `--no-token` ([SD-18](../deployment/serve-decisions.md#sd-18-the-person-in-the-served-page-sets-up-providers-and-an-agent-still-cannot)). `biorouter configure` still works before or while `serve` runs; its changes reach new chats after `serve` restarts, while changes made in the browser apply at once. When a new release is out, the page can also update `serve` and restart it on the same address ([SD-19](../deployment/serve-decisions.md#sd-19-the-person-on-the-page-updates-serve-and-it-comes-back-on-the-same-address)). [Reaching Biorouter from a browser](../deployment/browser-access.md) covers the access token, remote access and troubleshooting.

### web

> **Deprecated.** Use [`serve`](#serve) instead. `web` serves a minimal standalone chat page rather than the Biorouter interface, and its default port collides with `biorouterd`'s. It is kept for now; new deployments should not use it.
>
> Since 2026-09-11 it lists no chats and returns no transcripts, and it opens a private chat only if it started that chat itself while running a private model. Continue any other private chat in the desktop app. [SD-13](../deployment/serve-decisions.md#sd-13--biorouter-web-serves-no-transcripts-and-opens-no-private-chat-it-did-not-start) records why.

Start a new session in biorouter Web, a lightweight web-based interface launched via the CLI that mirrors the desktop app's chat experience.

biorouter Web is particularly useful when:

- You want to access biorouter with a graphical interface without installing the desktop app
- You need to use biorouter from different devices, including mobile
- You're working in an environment where installing desktop apps isn't practical

> **Warning.** Don't expose the web interface to the internet without proper security measures.

**Options:**

- **`-p, --port <PORT>`**: Port number to run the web server on. Default is `3000`
- **`--host <HOST>`**: Host to bind the web server to. Default is `127.0.0.1`
- **`--open`**: Automatically open the browser when the server starts
- **`--auth-token <TOKEN>`**: Require a password to access the web interface

**Usage:**

```bash
# Start web interface at `http://127.0.0.1:3000` and open the browser
biorouter web --open

# Start web interface at `http://127.0.0.1:8080` 
biorouter web --port 8080

# Start web interface accessible from local network at `http://192.168.1.7:8080`
biorouter web --host 192.168.1.7 --port 8080

# Start web interface with authentication required
biorouter web --auth-token <TOKEN>
```

> **Note.** Use `Ctrl+C` to stop the server.

**Limitations:**

While the web interface provides most core features, be aware of these limitations:

- Some file system operations may require additional confirmation
- Extension management must be done through the CLI
- Certain tool interactions might need extra setup
- Configuration changes require a server restart

## Terminal integration

### term

Run a Biorouter session tied to your terminal window. Each terminal keeps its own persistent session and resumes it automatically. This is the command that installs the `@biorouter` and `@g` aliases described below.

**Subcommands:**

- **`init <SHELL>`**: Print the shell initialization script to evaluate from your shell profile. `--default` sends anything you type that is not a command to biorouter
- **`run <PROMPT>...`**: Run a prompt in the terminal session. Multiple words need no quotes
- **`info`**: Print compact session info (token usage, model) for prompt integration, for example `●○○○○ sonnet`

**Usage:**

```bash
# Set up, once
echo 'eval "$(biorouter term init zsh)"' >> ~/.zshrc
source ~/.zshrc

biorouter term run list files in this directory
```

### @biorouter / @g

Ask biorouter questions directly from your shell prompt, with command history included in the context. These aliases are created when you set up terminal integration.

**Examples:**

```bash
# Ask questions with command history context
@biorouter create a python script to process these files
@biorouter create a PR description summarizing these changes
@g how do I fix these permission denied errors?
```

## Interactive session features

### Slash commands

The desktop composer, terminal UI (TUI), and classic CLI share these agent commands:

| Command | Action |
| --- | --- |
| `/compact` (alias `/summarize`) | Summarize the current chat to reduce context length. |
| `/clear` | Clear the current chat history. |
| `/effort [quick\|normal\|deep]` | Show or change this chat's reasoning effort. |
| `/goal <condition>` or `/goal clear` | Work toward a condition, or clear the goal. |
| `/loop <interval> <prompt>` | Run a prompt repeatedly; use `/loop` for status and stop syntax. |
| `/schedule <schedule> <prompt>` | Schedule a recurring prompt; use `/schedule list` to inspect jobs. |
| `/bug [description]` | Report a Biorouter bug. The agent investigates the chat, the documentation and the source, then drafts an issue you approve before anything is filed. See [Diagnostics and bug reports](../troubleshooting/diagnostics-and-bug-reports.md#asking-biorouter-to-report-the-bug). |
| `/multiplex <task>` | Split a large task among subagents that work in stages. Only you can start it. See [Multiplex](../agent-loop/multiplex.md). |
| `/<workflow-command> [arguments]` | Run a configured workflow shortcut. A missing or invalid workflow reports an error. |

Type `/` to browse commands in the desktop or TUI; the classic CLI uses Tab completion.
Workflow shortcuts cannot reuse built-in command names or resource-reference syntax.

Resource references select a capability, active extension, skill, or knowledge base for the
agent's next response. They are not navigation commands and do not grant permissions:

| Reference | Example |
| --- | --- |
| `/ext:<id>` | `/ext:developer Explain the current project` |
| `/ext(<name with spaces>)` | `/ext(Biorouter Copilot) Inspect the approved test app` |
| `/skill:<name>` or `/skill(<name with spaces>)` | `/skill(literature review) Summarize these papers` |
| `/kb:<id>` or `/kb(<id with spaces>)` | `/kb:project-notes Find the latest decision` |

The desktop picker inserts references as chips, keeping their exact identifiers and
current display names. If a custom extension uses a bundled capability name, rename
it in Settings → Extensions before referring to it explicitly; those ambiguous custom
entries are omitted from the picker. Biorouter Copilot replaces the former Computer Use
and legacy Computer Controller display names; the `computercontroller` identifier remains
compatible. `/extend` is not an extension command: it gives guidance to use `/ext:`
instead. Biorouter Copilot still requires its normal runtime, OS permissions, and per-task
approval.

The desktop also offers `/knowledge` as a Knowledge reference shortcut and `/diverge`
to continue an existing conversation in a new chat. The message action is also labelled
**Diverge**. Start a chat before using it.

In the desktop composer, `/bug` followed by a space becomes a **Report a bug** chip at the
start of the message, and `/multiplex` a **Multiplex** chip. The chip is only how the composer
draws it: the message is still sent as `/bug <text>`.

The TUI and classic CLI additionally support `/help` (alias `/?`), `/exit` (alias `/quit`),
`/rename <name>`, `/diverge [name]`, `/model`, `/dictate` (record into the prompt, same as Ctrl+T; also
`status` and `retry`) and `/dictionary add|review|scan`; see
[Dictation in terminal chats](#dictation-in-terminal-chats). `/model` shows the model the chat runs on, by its name
(`Model: Claude Haiku 5.5 (Amazon Bedrock).`). A running terminal chat cannot switch its model, so
`/model` followed by anything prints the command that does, and sends nothing to the model: exit, then run
`biorouter session --resume --session-id <id> --provider <provider> --model <model>`. That command checks the
new model against the chat's privacy tier and refuses a public model for a private chat. The TUI also has `/decisions`, an overlay listing the
chat's decision-model calls by source and by recent turn; ↑↓ selects a source, Enter shows its
last calls and Esc goes back. In the TUI and the classic CLI a turn's decision calls show as one
line per source (`◇ Monitor 'Form reached': 18 checks this turn · 18 quiet · last P 0.31`), never
one line per call, and the reply of a chat whose main model is a decision model shows as a small
card with a bar per option. Such a chat has no running context, so neither prints a context
meter for it, and `/compact` answers that there is no context to compact, without announcing a
compaction or asking you to confirm one first. The TUI's decision card names a Baseten model by
its alias (`joey-1`). The following commands
are **classic CLI only**; start it with `BIOROUTER_CLI_CLASSIC=1 biorouter session`:

- `/builtin <names>` — add built-in extensions by name, comma-separated.
- `/extension <command>` — add a stdio extension, with optional `ENV=value` prefixes.
- `/mode <name>` — select `auto`, `approve`, `chat`, or `smart_approve` mode.
- `/plan [message]` and `/endplan` — enter or leave plan mode. Biorouter asks before it acts on a
  plan, because that clears the message history. The question is a list that opens on **No**. No
  keeps the chat in plan mode: reply to change the plan, or type `/endplan` to leave.
- `/workflow [file.yaml]` — export the current conversation as a workflow.
- `/t [light|dark|ansi]` — cycle or set the terminal theme.
- `/r` — toggle full, untruncated tool output.

### Questions in terminal chats

When the agent waits for your answer, `biorouter session` asks the question at the terminal, one
part at a time, with each choice numbered. Answer with a number, several numbers such as `1,3`, a
choice's label, or your own words. Enter on an empty line keeps the value shown, `s` skips, and
Ctrl+C stops the question and the turn with it. In the terminal interface Esc skips too. When an
answer ends with one question that picks, a reply of `2`, `1,3` or a choice's label is sent as that
answer's words. A run without a terminal cancels another extension's question and says so on
stderr. The prompt and its keys are in
[asking with questions, forms and controls](../a2ui/asking.md#in-the-terminal).

### Dictation in terminal chats

At your own interactive terminal, press Ctrl+T or type `/dictate` to record into the TUI, classic CLI, or shared daemon chat prompt. Press Enter or Ctrl+T to stop. Escape or Ctrl+C cancels only the recording. The transcript appears in the input at the cursor; press Enter again to send it. A recording made while the TUI streams a reply does not stop that reply. Nothing is sent automatically. The text is kept in your [dictation history](../dictation/history.md) for that chat, as `biorouter dictate` keeps it.

`BIOROUTER_CLI_DICTATION_KEY` changes the Ctrl key letter; an empty value turns off the chord while `/dictate` remains available. When it matches `BIOROUTER_CLI_NEWLINE_KEY`, the newline chord wins and the TUI reports the clash. In the TUI a letter the interface already binds (B, C, D or O) is not offered as the dictation key. `/dictate status` shows the terminal state, and `/dictate retry` retries a failed transcription while its recording remains in memory for up to five minutes. After three failures within ten seconds, dictation pauses for that chat.

`/dictionary add <term>` adds a term from the current TUI or classic chat. A term added in a private chat stays private and carries that chat's institution scope. `/dictionary review` opens the suggested terms for local review. `/dictionary scan` looks for words in your recent chats on public models, as `biorouter dictionary suggestions scan` does; Esc (TUI) or Ctrl+C (classic chat) stops it and keeps what it found. A correction to a dictated term before sending can teach the personal dictionary after the message is accepted.

### Themes

The `/t` command controls the syntax highlighting theme for markdown content in biorouter CLI responses. This affects the styles used for headers, code blocks, bold/italic text, and other markdown elements in the response output.

**Commands:**

- `/t` - Cycles through themes: `light` → `dark` → `ansi` → `light`
- `/t light` - Sets `light` theme (subtle light colors)
- `/t dark` - Sets `dark` theme (subtle darker colors)
- `/t ansi` - Sets `ansi` theme (most visually distinct option with brighter colors)

**Configuration:**

- The default theme is `ansi`. A saved or environment value that is not `light`, `dark` or `ansi` falls back to `dark`
- The theme setting is saved to the [configuration file](../configuration/config-file-reference.md) as `BIOROUTER_CLI_THEME` and persists between sessions
- The saved configuration can be overridden for the session using the `BIOROUTER_CLI_THEME` [environment variable](../configuration/environment-variables.md#session-management)

> **Note.** Syntax highlighting styles only affect the font, not the overall terminal interface. The `light` and `dark` themes have subtle differences in font color and weight.

The biorouter CLI theme is independent from the biorouter Desktop theme.

**Examples:**

```bash
# Start a named session
biorouter session --name use-custom-theme

# Toggle theme during a session
/t

# Set the light theme during a session
/t light
```

> **Note.** The first example starts a session only; set `BIOROUTER_CLI_THEME` in the environment, as described under Configuration above, to choose the theme for that session.

## Navigation and controls

### Keyboard shortcuts

These are the keys of a chat in the terminal. The desktop app's are in [Keyboard shortcuts](../desktop-ui/keyboard-shortcuts.md).

**In the full screen chat** (`biorouter session`):

| Key | What it does |
| --- | --- |
| `Enter` | Send. During a turn the message waits and is sent when the turn ends. |
| `Ctrl+J` | New line. `Shift+Enter` and `Alt+Enter` also work where the terminal reports them. |
| `Ctrl+C` | Stop the running turn. With nothing running, clear the text; on an empty line, leave. |
| `Ctrl+D` | Leave. |
| `Up`, `Down` | Recall earlier messages while the text is one line and no turn runs. Otherwise move the cursor. |
| `Page Up`, `Page Down` | Scroll the conversation. |
| `/` | List commands, skills, extensions and knowledge bases. `Tab` or `Enter` picks one. |
| `Ctrl+A`, `Ctrl+X`, `Ctrl+V` | Select all, cut and paste in the message. |
| `Ctrl+T` | Start or stop [dictation](#dictation-in-terminal-chats). |
| `Ctrl+B` | Show or hide the subagent pane. |
| `Ctrl+O` | Move into the subagent pane and back. |

**In the classic prompt** (`BIOROUTER_CLI_CLASSIC=1 biorouter session`): `Enter`, `Ctrl+J`, `Ctrl+C` and `Ctrl+T` do the same, `Up` and `Down` go through earlier messages, and `Ctrl+R` searches them.

`BIOROUTER_CLI_NEWLINE_KEY` changes the letter of `Ctrl+J`, and `BIOROUTER_CLI_DICTATION_KEY` the letter of `Ctrl+T`.

When a tool call or Biorouter Copilot needs your approval, the question opens on **Deny**, its first answer, so `Enter` alone denies it. The answers stand in this order:

- **A tool call:** Deny, Allow, Always Allow, Cancel. A call that shows a warning has no Always Allow.
- **A folder outside the working folder:** Deny, Allow, Allow for this session, Cancel.
- **A change to a setting:** Deny, Allow.
- **Biorouter Copilot:** Deny, Only let it look, Allow. The full screen chat adds Cancel.

`Up` and `Down` move to another answer. `Up` stops at the first answer and `Down` at the last one, so `Up` from Deny stays on Deny. In the classic prompt `h` and `k` also move up, `j` and `l` down. `Esc` cancels the response. It only denies, and the reply goes on, at a change to a setting in the full screen chat and at the Biorouter Copilot question in the classic prompt.

A line you finished typing before the question opened does not answer it.

**In the classic prompt, do not type or paste while a reply runs.** Biorouter also uses this prompt when its output is not a terminal. Keys that still arrive when a question opens, from your typing or from a large paste, can move the choice and confirm it, also with Allow. This is so for every question in the list above, and for the question whether to act on a plan. Stop typing when a question opens, and read which answer is marked before you press `Enter`.

Only when the keys arrive without a pause does Biorouter not ask: the answer is Deny, one line says why, and the chat goes on. Part of the paste is dropped, and the rest goes to the chat as your next messages. When a very large paste arrives after the question is drawn, the question takes no other key until the paste is used up.

The full screen chat takes no letters at a question, so typing there moves nothing and `Enter` alone still denies.

A chat that runs on the shared daemon asks you to type `allow_once` or `deny` instead, and `Enter` alone approves nothing there.

When you stop a turn, the chat keeps your message and stores one note that you cancelled the turn, which you see on screen and the model reads with your next message. Cancel at a tool approval ends the turn the same way. A turn that had already finished keeps no note.

### Command history search

In the classic prompt, `Ctrl+R` searches the messages you sent earlier, so you can run one again without typing it. The full screen chat has no such search.

**How it works:**

1. Press `Ctrl+R` at the classic prompt
2. Type a search term
3. Navigate through the results using:
   - `Ctrl+R` to cycle backwards through earlier matches
   - `Ctrl+S` to cycle forward through newer matches
4. Press `Return` (or `Enter`) to run the found command, or `Esc` to cancel

For example, instead of retyping this long command:

```text
analyze the GWAS summary statistics file and suggest follow-up enrichment analyses
```

Use the `"GWAS summary"` or `"enrichment"` search term to find and rerun it.

**Search tips:**

- **Distinctive terms work best**: Choose unique words or phrases to help filter the results
- **Partial matches and multiple words are supported**: You can search for phrases like `"gith"` and `"run the unit test"`

## Related documentation

- [CLI QA checklist](qa-checklist.md) — the manual and headless verification script covering every command on this page.
- [Configuration file reference](../configuration/config-file-reference.md) — the `config.yaml` keys behind `biorouter configure` and the theme setting.
- [Environment variables](../configuration/environment-variables.md) — per-invocation overrides for the same settings, including `BIOROUTER_CLI_THEME`.
- [Managing sessions](../getting-started/managing-sessions.md) — how sessions are stored, resumed, and pruned behind the `session` subcommands.
- [Workspace control](../agent-loop/workspace-control.md) — the daemon routes behind `session watch`, `send`, `attach`, and `cancel`, and the agent-side tools that do the same things.
- [Decision models](../agent-loop/decision-models.md): what a decision model is, monitors, the `decide` tool and phase gates, behind `decide`, `models decision list`, `session decisions` and `session monitors`.
- [Reaching Biorouter from a browser](../deployment/browser-access.md) — the full guide to `serve`: the access token, reaching it from another machine, and what a browser session cannot do.
- [Local dictation](../dictation/README.md): how the speech engine, the speech models and the personal dictionary work behind `dictation`, `dictate`, `transcribe` and `dictionary`, and how dictation behaves in a terminal session.
- [Creating and sharing workflows](../workflows/creating-and-sharing-workflows.md) — how to author the workflow files that `run --workflow`, `workflow`, and `schedule` consume.
