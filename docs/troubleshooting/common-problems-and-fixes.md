# Common problems and fixes

> **What this is.** A reference of the problems users hit most often with biorouter, each with the symptom, the cause where it is known, and the fix. Roughly twenty independent entries, grouped by the part of the system they affect.
> **Status:** Current, with one exception noted in place: the stack trace under [API errors](#api-errors) comes from an older Python agent and cannot be produced by Biorouter.
> **Audience:** end users

biorouter, like any system, may run into occasional issues. Use the contents below to jump to the entry that matches your symptom; entries are independent, so you do not need to read the page in order. If nothing here matches, generate a diagnostics bundle and open an issue — see [Getting further help](#getting-further-help).

> **Note.** The [GitHub issues page][github-issues] is here to help. For the fastest support, generate a [diagnostic report](diagnostics-and-bug-reports.md) first — it helps maintainers understand your setup quickly.

## Contents

- [Expected behaviour that can look like a problem](#expected-behaviour-that-can-look-like-a-problem)
- [Sessions and long-running work](#sessions-and-long-running-work)
- [Providers and models](#providers-and-models)
- [Secrets and the system keyring](#secrets-and-the-system-keyring)
- [Extensions and package runners](#extensions-and-package-runners)
- [System permissions](#system-permissions)
- [Dictation and the microphone](#dictation-and-the-microphone)
- [Uninstalling biorouter or removing cached data](#uninstalling-biorouter-or-removing-cached-data)
- [Getting further help](#getting-further-help)

## Expected behaviour that can look like a problem

Two behaviours are reported as bugs often enough to belong here, but both are intended.

### biorouter edits files

biorouter can and will edit files as part of its workflow. To avoid losing personal changes, use version control to stage your personal edits. Leave biorouter edits unstaged until reviewed. Consider separate commits for biorouter's edits so you can easily revert them if needed.

### New workflow warning

The first time you run a given workflow in biorouter Desktop, you'll see a `New Workflow Warning` dialog that allows you to review the workflow's title, description, and instructions. If you trust the workflow, click `Trust and Execute` to continue. You won't be prompted again for the same workflow unless it changes.

This warning helps protect against inadvertently executing potentially harmful workflow code. For how workflows are defined and shared, see the [workflows guide](../workflows/README.md).

## Sessions and long-running work

### Interrupting biorouter

If biorouter is heading in the wrong direction or gets stuck, you can interrupt it to correct its actions or provide additional information. The interrupt controls available inside a running session are listed under [interactive session features](../cli/command-reference.md#interactive-session-features).

### Stuck in a loop or unresponsive

In rare cases, biorouter may enter a "doom spiral" or become unresponsive during a long chat. This is often resolved by ending the current chat and starting a new chat.

1. Hold down `Ctrl+C` to cancel.
2. Start a new chat:

   ```sh
   biorouter session
   ```

> **Note.** For particularly large or complex tasks, break them into smaller chats.

### Preventing long-running commands

If you use biorouter CLI and work with web development projects, you may encounter commands that cause biorouter to hang indefinitely. Commands like `npm run dev`, `python -m http.server`, or `webpack serve` start development servers that never exit on their own.

You can prevent these issues by customizing your shell to handle these commands differently when biorouter runs them. See [customizing shell behaviour](../configuration/environment-variables.md#customizing-shell-behaviour) for details on using the `BIOROUTER_TERMINAL` environment variable.

### The shared daemon does not start under a long folder path

`biorouter session --shared-daemon` and `biorouter crew` start a background daemon that serves your profile on a Unix socket at `<state folder>/daemon/daemon.sock`. A Unix socket path has a fixed limit: 103 bytes on macOS and 107 on Linux. When the state folder sits deep in a long path, usually because `BIOROUTER_PATH_ROOT` points at a long folder such as a test sandbox, the socket path passes that limit and the daemon cannot bind it. Biorouter checks this before it starts anything and stops with a message like this one:

```text
The daemon cannot start: its socket path /Users/me/projects/a-very-long-folder/…/state/daemon/daemon.sock is 131 bytes long, and this system allows at most 103. Set BIOROUTER_PATH_ROOT to a folder whose path is at least 28 bytes shorter.
```

Set `BIOROUTER_PATH_ROOT` to a shorter folder and run the command again. A short symbolic link to the long folder works too, for example `ln -s /long/path/to/root ~/br` and then `BIOROUTER_PATH_ROOT=~/br`. When the daemon starts and then stops for another reason, the message reads `The daemon did not start:` followed by the error the daemon wrote, and names the file that holds its full startup output, `<state folder>/daemon/startup.log`.

### Context length exceeded error

This error occurs when the input provided to biorouter exceeds the maximum token limit of the LLM being used. To resolve this, try breaking down your input into smaller parts. You can also use [`.biorouterhints`][biorouterhints] as a way to provide biorouter with detailed context, and use message queues in biorouter Desktop.

## Providers and models

### Using the Ollama provider

First [install Ollama and pull a model](../getting-started/choosing-a-model-provider.md#ollama-local)
on the computer at the configured address. Biorouter 1.94.1 checks that server and the
selected installed model before inference. Read the reason shown, correct the service,
address or model, then choose **Check again**. Setting `OLLAMA_HOST` does not start the
service. Earlier versions may show the request errors below, measured with Ollama 0.40.2.

```text
Request failed: error sending request for url (http://127.0.0.1:11434/api/chat) (failed to connect to 127.0.0.1:11434, check that the port is correct).
```

This means Biorouter could not reach the configured endpoint. Start Ollama on that
computer and check `OLLAMA_HOST` and network access. Versions of Biorouter before
October 2026 named `/v1/chat/completions` in this message instead of `/api/chat`.

```text
Request failed: Ollama model not found: qwen3.8:27b is not downloaded on this Ollama server. Run: ollama pull qwen3.8:27b  (Ollama said: model 'qwen3.8:27b' not found).
```

means the server is running but the model is not pulled; run the command it names.

Use one of the two recommended models, `qwen3.8:27b` (the default) or `gemma4:31b`. Many other Ollama models cannot call tools reliably: some write every tool call as JSON text, some return empty replies, and some (such as `deepseek-r1:8b`) never call a tool and invent its output. [Tool-call protocols](../providers/ollama/tool-call-protocols.md#which-models-to-use) lists what 12 models did and which to avoid.

### The model writes JSON instead of calling tools

If a local model answers with text such as `{"name": "developer__shell", "arguments": {...}}` instead of running the tool:

1. **Update Ollama** to 0.32.12 or later, which the recommended model `qwen3.8:27b` needs. Versions before 0.12.6 also cut a prompt that does not fit the context window instead of refusing it, and a model that sees only the end of biorouter's instructions writes invented tool calls as text. Biorouter now discards a reply to a prompt the server cut and says so, but it cannot make an old server stop cutting.
2. **Read the error.** A prompt that does not fit now stops the turn with a message naming the prompt size and the window. If it says biorouter's instructions and tools alone fill the window, set `OLLAMA_NUM_CTX` higher or turn off extensions you are not using.
3. **Switch to a recommended model**, `qwen3.8:27b` or `gemma4:31b`. Some models, such as `qwen2.5-coder:7b`, write every call as text through Ollama whatever the prompt. Biorouter runs such a call only when the whole reply is the call, every tool it names was offered, and its arguments are valid for that tool; a call that follows other text is shown as text.

[Context window and settings](../providers/ollama/context-window-and-settings.md) explains how biorouter sizes the window and catches a cut prompt.

### "Provider reported an error while streaming" with Llama Server

A chat on the Llama Server provider stops with this message, sometimes after part of the answer has appeared, and a later message in the same chat may work:

```text
Ran into this error: Request failed: Provider reported an error while streaming. Contact your provider administrator.

Retrying will not help: this one returns the same way until its cause changes.
```

**Cause.** Biorouter 1.92.1 and earlier started `llama-server` with its default of four request slots sharing one context cache, 64k tokens on most computers. Every Biorouter request carries about 31k tokens of instructions and tool descriptions, so requests with different prompts running at the same time can fill that cache: two chats in different folders, a subagent or an app's agent beside a chat, or a scheduled job that runs during a chat. When they do not fit, `llama-server` stops every request it is running with `Context size has been exceeded.`, and those versions reported that as the message above. Nothing about your setup has to be wrong, and retrying does help once the other requests finish.

**Fix.**

1. **Update biorouter** to 1.93.0 or later. Llama Server then runs one request at a time and queues the rest, so requests cannot collide in the cache.
2. **If it still happens**, the server is most likely one you started yourself: check whether `LLAMACPP_EXTERNAL_HOST` points at a `llama-server` running with its default settings, which share one cache between four slots. Start that server with `--parallel 1`, or give it a larger `--ctx-size`. Newer versions of biorouter name this failure ("ran out of room in its shared context cache") and retry it instead of giving up.

### A reply stops partway on OpenRouter, or comes back empty

Before 1.94.6, a temporary failure that OpenRouter reported inside the stream (a 502, an overloaded upstream, a mid-stream 429) ended the turn with "Provider reported an error while streaming" and "Retrying will not help", and an empty reply ended a `biorouter run` as a success with no answer.

**Update biorouter** to 1.94.6 or later. A temporary failure inside a stream is now retried once, and the message names its code. An empty reply gets one more attempt; if the second reply is empty too, the turn stops with "The model sent an empty reply again" and a headless run exits as a provider failure. If either repeats, switch to another model or route. Errors that a retry cannot fix (a refused key, no credit, a content filter) still stop at once. [Stream faults, empty replies and streamed reasoning](../providers/stream-faults-and-empty-replies.md) lists how each error is read.

### Connection error with the Ollama provider on WSL

If you encounter an error like this when setting up Ollama as the provider in biorouter:

```text
Execution error: error sending request for url (http://localhost:11434/v1/chat/completions)
```

This likely means that the local host address is not accessible from WSL.

1. Check if the service is running:

   ```bash
   curl http://localhost:11434/api/tags
   ```

   If you receive a `failed to connect` error, it’s possible that WSL is using a different IP for localhost. In that case, run the following command to find the correct IP address for WSL:

   ```bash
   ip route show | grep -i default | awk '{ print $3 }'
   ```

2. Once you get the IP address, use it in your biorouter configuration instead of localhost. For example:

   ```text
   http://172.24.80.1:11434
   ```

If you still encounter a `failed to connect` error, you can try using WSL's [mirrored networking mode](https://learn.microsoft.com/en-us/windows/wsl/networking#mirrored-mode-networking) setting if you using Windows 11 22H2 or higher.

### Handling rate limit errors

biorouter may encounter a `429 error` (rate limit exceeded) when interacting with LLM providers. The recommended solution is to use a provider that provides built-in rate limiting. For the retry and backoff settings biorouter exposes per provider, see [provider retries](../configuration/environment-variables.md#provider-retries).

### API errors

You may run into an error like the one below when there are issues with your LLM API tokens, such as running out of credits or incorrect configuration:

```text
Traceback (most recent call last):
  File "/Users/admin/.local/pipx/venvs/example-agent/lib/python3.13/site-packages/exchange/providers/utils.py",
line 30, in raise_for_status
    response.raise_for_status()
    ~~~~~~~~~~~~~~~~~~~~~~~~~^^
  File "/Users/admin/.local/pipx/venvs/example-agent/lib/python3.13/site-packages/httpx/_models.py",
line 829, in raise_for_status
    raise HTTPStatusError(message, request=request, response=self)
httpx.HTTPStatusError: Client error '404 Not Found' for url
'https://api.openai.com/v1/chat/completions'

...
```

> **Warning.** This Python traceback is an old example from a Python agent installed with pipx, not output from Biorouter. Biorouter is a Rust program and cannot emit a `pipx`/`httpx` trace, so do not try to match your error against it. The surrounding advice still applies to the equivalent credential and credit errors in Biorouter.

This error typically occurs when LLM API credits are exhausted or your API key is invalid. To resolve this issue:

1. Check your API credits:
    - Log into your LLM provider's dashboard.
    - Verify that you have enough credits. If not, refill them.
2. Verify your API key:
    - Run the following command to reconfigure your API key:

    ```sh
    biorouter configure
    ```

For detailed steps on updating your LLM provider, refer to the [installation guide][installation].

### GitHub Copilot provider configuration

If you encounter errors when configuring GitHub Copilot as your provider, try these workarounds for common scenarios.

#### Container and keyring issues

If you're running biorouter in Docker containers or Linux environments without keyring support, authentication may fail with keyring errors like:

```text
Failed to save token: Failed to access keyring: Platform secure storage failure: DBus error: Using X11 for dbus-daemon autolaunch was disabled at compile time
```

biorouter tries to use the system keyring (which requires DBus and X11) to securely store your GitHub token, but these aren't available in containerized or headless environments.

To resolve, use the `BIOROUTER_DISABLE_KEYRING` environment variable to tell biorouter to store secrets in files instead. This example sets the variable only while executing the `biorouter configure` command:

```bash
BIOROUTER_DISABLE_KEYRING=1 biorouter configure
```

See [Keychain and keyring errors](#keychain-and-keyring-errors) for more details on keyring alternatives.

## Secrets and the system keyring

### Keychain and keyring errors

biorouter tries to use the system keyring to store secrets. In environments where there is no keyring support, you may see an error like:

```text
Error Failed to access secure storage (keyring): Platform secure storage failure: DBus error: The name org.freedesktop.secrets was not provided by any .service files
Please check your system keychain and run 'biorouter configure' again.
If your system is unable to use the keyring, please try setting secret key(s) via environment variables.
```

In this case, you will need to set your provider specific environment variable(s), which can be found at [Supported LLM providers][configure-llm-provider].

You can set them either by doing:

- `export GOOGLE_API_KEY=$YOUR_KEY_HERE` - for the duration of your session
- in your `~/.bashrc` or `~/.zshrc` - (or equivalents) so it persists on new shell each new session

Then select `No` when `biorouter configure` asks whether to save the value in Biorouter's settings, so the key stays in your environment only.

```text
$ biorouter configure

Welcome to biorouter! Let's get you set up with a provider.
  you can rerun this command later to update your configuration

┌   biorouter-configure
│
◇  Which model provider should we use?
│  Google Gemini
│
◇  GOOGLE_API_KEY is set via environment variable
│
◇  Save this value in Biorouter's settings?
│  No
│
◇  Select a model:
│  gemini-3.1-pro-preview
```

You may also use the `BIOROUTER_DISABLE_KEYRING` environment variable, which disables the system keyring for secret storage. Set to any value (e.g., "1", "true", "yes"), to disable. The actual value doesn't matter, only whether the variable is set.

When the keyring is disabled, secrets are stored here:

- macOS/Linux: `~/.config/biorouter/secrets.yaml`
- Windows: `%APPDATA%\UCSF\biorouter\config\secrets.yaml`

## Extensions and package runners

### Start with `biorouter doctor`

Before working through the fixes below by hand, run:

```bash
biorouter doctor
```

It prints one status line per prerequisite (Git, uv, Python 3, Node.js, AWS CLI, `llama-server`, the Rust toolchain) and says whether `biorouter` is on your PATH, so it names the missing piece directly. To hand a failing prerequisite to Biorouter itself, run `biorouter doctor --fix <dependency>`, for example `biorouter doctor --fix uv`, or leave the name off to take the first missing required one.

### Hermit errors

If you see an issue installing an extension in the app that says "hermit:fatal", you may need to reset your hermit cache. biorouter uses a copy of hermit to ensure npx and uvx are consistently available. If you have already used an older version of hermit, you may need to clean up the cache — on Mac this cache is at

```bash
sudo rm -rf ~/Library/Caches/hermit
```

### Package runners

Many of the external extensions require a package runner. For example, if you run into an error like this one:

```text
Failed to start extension `{extension name}`: Could not run extension command (`{extension command}`): No such file or directory (os error 2)
Please check extension configuration for {extension name}.
```

... it signals that the extension may not have been installed and you need the package runner in order to do so.

An example is the GitHub extension whose command is `npx -y @modelcontextprotocol/server-github`. You'd need [Node.js](https://nodejs.org/) installed on your system to run this command, as it uses `npx`.

### Node.js extensions not activating on Windows

If you encounter the error `Node.js installer script not found` when trying to activate Node.js-based extensions on Windows, this is likely due to biorouter not finding Node.js in the expected system path.

Symptoms:

- Node.js is installed and working (verified with `node -v` and `npm -v`).
- Other extensions (like Python-based ones) work fine.
- The error occurs specifically when activating Node.js extensions.

This issue typically occurs when Node.js is installed in a non-standard location. biorouter expects to find Node.js in `C:\Program Files\nodejs\`, but it may be installed elsewhere (e.g., `D:\Program Files\nodejs\`). To fix it:

1. **Check your Node.js installation path:**

   ```powershell
   where.exe node
   ```

2. **If Node.js is not in `C:\Program Files\nodejs\`, create a symbolic link:**
   - Open PowerShell as Administrator.
   - Create a symbolic link to redirect biorouter to your actual Node.js installation:

   ```powershell
   mklink /D "C:\Program Files\nodejs" "D:\Program Files\nodejs"
   ```

   (Replace `D:\Program Files\nodejs` with your actual Node.js installation path.)

3. **Restart biorouter** and try activating the extension again.

This creates a symbolic link that allows biorouter to find Node.js in the expected location while keeping your actual installation intact.

### Malicious package detected

If you see an error about a "blocked malicious package" when trying to use an extension, it means the extension was blocked because malware was detected in a package used by the extension. The error message will contain details about the package, for example:

```text
Blocked malicious package: package-name@1.0.0 (npm). OSV MAL advisories: MAL-2024-1234
```

Steps to resolve:

1. **Find an alternative**: Look for similar extensions in the [extensions directory][extensions-directory] or [PulseMCP](https://www.pulsemcp.com/servers).
2. **Optional verification**: Verify the source of the blocked extension or the package name/publisher.
3. **Report false positives**: If you believe this is an error, please [open an issue][github-issues].

This security check only applies to locally-executed external extensions that use PyPI (`uvx` or `pipx run`) or NPM (`npx`). The check uses real-time data from the OSV database; if the security service is unavailable, extensions will still install normally.

As a best practice, only install extensions from trusted, official sources.

### Airgapped and offline environments

If you're working in an airgapped, offline, or corporate-restricted environment, you may encounter issues where MCP server extensions fail to activate or download their runtime dependencies.

Symptoms:

- Extensions fail to activate with error messages about missing runtime environments.
- Errors containing "hermit:fatal" or failed internet downloads.
- Extensions work on personal machines but fail in corporate/restricted networks.
- Error messages like: `Failed to start extension: Could not run extension command`.

biorouter Desktop uses **"shims"** (packaged versions of `npx` and `uvx`) that automatically download runtime environments via Hermit. In restricted networks, these downloads fail. The workaround is to use custom command names:

1. **Create alternatively named versions of package runners on your system:**

   ```bash
   # For uvx (Python packages)
   ln -s /usr/local/bin/uvx /usr/local/bin/runuv
   
   # For npx (Node.js packages)  
   ln -s /usr/local/bin/npx /usr/local/bin/runnpx
   ```

2. **Update your MCP server configurations to use the custom names:**

   Instead of:

   ```yaml
   extensions:
     example:
       cmd: uvx
       args: [mcp-server-example]
   ```

   Use:

   ```yaml
   extensions:
     example:
       cmd: runuv  # This bypasses biorouter's shims
       args: [mcp-server-example]
   ```

3. **Why this works:** biorouter only replaces known command names (`npx`, `uvx`, `jbang`, etc.) with its packaged shims. Custom names are passed through unchanged to your system's actual executables.

4. **Require more changes**: In a corporate proxy environment or airgapped environment where the above doesn't work, it is recommended that you customize and package up biorouter desktop with shims/config that will work given the network constraints you have (for example, TLS certificate limitations, proxies, inability to download required content etc).

## System permissions

### macOS permission issues

If you encounter an issue where the biorouter Desktop app shows no window on launch, it may be due to file and folder permissions. This typically happens because biorouter needs read and write access to the `~/.config` directory to create its log directory and file. Similarly, if tools fail to create files or directories during use, it could be caused by the same permission issue.

#### Checking permissions

1. Open Terminal.
2. Run the following command to check the current permissions for `~/.config`:

   ```sh
   ls -ld ~/.config
   ```

   Example output:

   ```text
   drwx------  7 yourusername  staff  224 Jan 15 12:00 /Users/yourusername/.config
   ```

`rwx` indicates you have read (r), write (w), and execute (x) permissions for your user. If you do not see `rwx` for your user, follow the steps below.

#### Granting read and write permissions

1. To add the correct permissions, run the following commands:

    ```sh
    chmod u+rw ~/.config
    ```

    If the `~/.config` directory does not exist, create it and then assign permissions:

      ```sh
      mkdir -p ~/.config
      chmod u+rw ~/.config
      ```

2. Verify the change:

    ```sh
    ls -ld ~/.config
    ```

If you still experience issues after fixing permissions, try launching biorouter with superuser (admin) privileges:

```sh
sudo /Applications/Biorouter.app/Contents/MacOS/Biorouter
```

> **Note.** Running biorouter with sudo may create files owned by root, which could lead to further permission issues. Use this as a troubleshooting step rather than a permanent fix.

#### Updating permissions in System Settings

1. Go to `System Settings` -> `Privacy & Security` -> `Files & Folders`.
2. Grant biorouter access.

## Dictation and the microphone

Local dictation records only while you dictate, and each operating system decides who may use the
microphone. Start with these two commands, which never open the microphone:

```bash
biorouter dictation status
biorouter dictation devices
```

`status` says whether this build can dictate, whether the processor can run the engine, which
speech model is installed and where, and what the terminal's microphone looks like; `biorouter
doctor` prints the same lines in its **Dictation** section. `devices` lists the microphones the
terminal can use. The full list of messages and what each means is in
[dictation surfaces](../dictation/surfaces.md#message-catalog).

### Microphone access on macOS, in the desktop app

**Symptom:** the microphone shows "Microphone access is off for Biorouter. Turn it on in System
Settings > Privacy & Security > Microphone, then restart Biorouter."

**Fix:**

1. Choose **Open settings** in that message, or open **System Settings > Privacy & Security >
   Microphone** yourself.
2. Turn on **Biorouter**.
3. Quit and reopen Biorouter. macOS applies a changed microphone permission only after the app
   restarts.

If Biorouter is not in the list, reset its entry and click the microphone again, so macOS asks:

```bash
tccutil reset Microphone com.electron.biorouter
```

Two related messages:

- "Your organization manages microphone access on this computer." Your organization's device
  management decides it; ask your IT department.
- "Biorouter could not open the microphone although macOS allows it. Restart Biorouter and try
  again."

### Microphone access on macOS, in a terminal

In a terminal, macOS asks for the terminal app (Terminal, iTerm2, Ghostty, VS Code), not for
Biorouter. The first `biorouter dictation test` or `biorouter dictate` makes it ask.

**Symptom:** "macOS gave Biorouter only silence, which usually means \<terminal app> is not
allowed to use the microphone." The message names your terminal app.

**Fix:** turn on your terminal app in **System Settings > Privacy & Security > Microphone**, then
quit and reopen the terminal app. If it is not listed, reset its entry with
`tccutil reset Microphone <bundle id>` and try again. A terminal app that never asks cannot use the
microphone on macOS at all: run Biorouter in Terminal, iTerm2, Ghostty or VS Code instead, or use
**Dictate to clipboard** in the Biorouter app.

Over SSH to a Mac there is no microphone at all: macOS lets only the logged in desktop session use
it, and `biorouter dictate` says so and lists the routes that work.

### Microphone access on Windows

Windows has no per app prompt for desktop apps. One switch, **Let desktop apps access your
microphone**, decides for the desktop app and for every terminal.

**Symptom:** in the app, "Microphone access is off for Biorouter. Turn on “Let desktop apps access
your microphone” in Settings > Privacy & security > Microphone." In a terminal, "Windows gave
Biorouter only silence."

**Fix:** choose **Open settings** in the app's message, or open **Settings > Privacy & security >
Microphone**, and turn on **Let desktop apps access your microphone**.

"The microphone is in use by another app, or the system blocked it." means another app holds the
microphone for itself, as some call and recording apps do. Close that app, then try again.

### Microphone on Linux

Linux shows no permission prompt; the app and the terminal reach the microphone through
PulseAudio or PipeWire.

- "No microphone found. Connect one or make it the system default, then try again." Check
  `biorouter dictation devices`, and pick the input in your desktop's sound settings.
- "The microphone is in use by another app, or the system blocked it." Close the app that holds
  it, or check that your sound server is running.
- "No audio system is running here (no PulseAudio, PipeWire or ALSA capture device)." You are on
  a server or a machine without a sound server. Over SSH, `biorouter dictate` lists the routes
  that work from your own computer: `biorouter serve` with an SSH tunnel, `biorouter dictate --copy`
  on your own computer and paste, or a recording copied over and transcribed with
  `biorouter transcribe <file>`.

For an audio setup Biorouter's own capture does not reach, `BIOROUTER_DICTATION_RECORDER` names a
command that writes raw 16 bit, 16 kHz, mono samples to its standard output, for example
`BIOROUTER_DICTATION_RECORDER="arecord -q -f S16_LE -r 16000 -c 1 -t raw"`.

### Microphone in a browser on `biorouter serve`

**Symptom:** "Allow the microphone for this site in your browser's site settings, then try again."

**Fix:** open the site settings for the address `serve` printed and allow the microphone. Biorouter
asks you once, before the first recording, to choose **Allow this time** unless you trust every
page at that address, because a browser's permission covers the whole address.

**Symptom:** "Dictation needs a secure address. Your browser blocks the microphone on
http://\<host>."

**Fix:** browsers offer the microphone only on `localhost` or HTTPS. Open Biorouter through an
SSH tunnel (`ssh -N -L 8765:127.0.0.1:8765 <host>`, then the address `serve` printed, with its
`?t=` part) or through an HTTPS address.

### Dictation in WSL

WSL2 delivers audio through WSLg's PulseAudio server. WSL1 has no audio.

- "WSL delivers audio through WSLg's PulseAudio server. Install the PulseAudio client library
  (`sudo apt install libpulse0`), then try again." Run that command inside WSL.
- "This WSL has no audio, because WSLg is not available or is turned off." WSLg is missing, or
  `guiApplications=false` is set in `.wslconfig`. Turn WSLg on, use the Biorouter app on Windows,
  or run `biorouter serve` inside WSL and open the address it prints in a Windows browser
  (`localhost` works in place of `127.0.0.1`).
- "WSL1 has no audio. Use Biorouter on Windows, or WSL2 with WSLg."

A speech model you already downloaded on the Windows side installs inside WSL with
`biorouter dictation install --from /mnt/c/Users/<you>/Downloads/`; it is checked by hash. In WSL,
`biorouter dictate --copy` copies through `powershell.exe Set-Clipboard`, which cannot keep the
text out of Windows clipboard history, so `--copy --no-history` is refused there.

## Uninstalling biorouter or removing cached data

You may need to uninstall biorouter or clear existing data before re-installing. biorouter stores data in different locations depending on your operating system. Secrets, such as API keys, are stored exclusively in the system keychain/keyring.

### macOS

#### Data locations

- **Config**: `~/.config/biorouter`
- **Data and sessions**: `~/.local/share/biorouter`
- **Logs**: `~/.local/state/biorouter`
- **Application Data**: `~/Library/Application Support/Biorouter`
- **Secrets**: macOS Keychain (credential named "biorouter").

`biorouter info` prints the first three for your own machine.

#### Removal steps

1. Stop any copies of biorouter running (CLI or GUI).

   - Consider confirming you've stopped them all via Activity Monitor.

2. Open Keychain Access and delete the credential called "biorouter", which contains all secrets stored by biorouter.
3. Remove data directories:

   ```bash
   rm -rf ~/.config/biorouter
   rm -rf ~/.local/share/biorouter
   rm -rf ~/.local/state/biorouter
   rm -rf ~/Library/Application\ Support/Biorouter
   ```

4. Delete the "biorouter" app from your Applications folder (if using biorouter Desktop).

### Linux

#### Data locations

- **Data/Sessions**: `~/.local/share/biorouter/`
- **Logs**: `~/.local/state/biorouter/`
- **Config**: `~/.config/biorouter/`
- **Secrets**: System keyring (if available)

#### Removal steps

- Stop any copies of biorouter running (CLI or GUI).
- Clear secrets from your system keyring (if applicable).
- Remove data directories:

  ```bash
  rm -rf ~/.local/share/biorouter/
  rm -rf ~/.local/state/biorouter/
  rm -rf ~/.config/biorouter/
  ```

### Windows

#### Data locations

- **Configuration, data and logs**: `%APPDATA%\UCSF\biorouter\`
- **Cache**: `%LOCALAPPDATA%\UCSF\biorouter\`
- **Desktop app state**: `%APPDATA%\Biorouter\`
- **Command line tool and helper programs**: `%LOCALAPPDATA%\Biorouter\`
- **Secrets**: Windows Credential Manager

Earlier releases kept the first two folders under a different author folder in the same two places. The desktop app moves them to the folders above when it starts, unless another Biorouter program is using the old folder at that moment; the move then waits for a later start.

#### Two folders after an update

If the old folder and the new one both exist, Biorouter uses the new one and leaves the old one exactly as it is. Anything saved in the old folder after the move (settings, chats, knowledge bases) does not appear in Biorouter. The desktop app says so when it starts, names the old folder and offers to open it; the daemon log says the same. This usually means an older copy of the `biorouter` command line tool ran after the update, or an earlier release of the app was opened.

To recover:

1. Quit Biorouter and every `biorouter` command that is running.
2. Update the command line tool: accept the Biorouter CLI update the desktop app offers, or run `biorouter setup-path` from the new release. Until then an older copy keeps writing to the old folder.
3. Decide which folder holds what you want to keep:
   - **The new one.** Copy anything you need out of the old folder, then delete the old folder. Biorouter never deletes it on its own.
   - **The old one.** Rename `%APPDATA%\UCSF\biorouter` to something else, for example `biorouter-newer`. The next time the desktop app starts, the old folder is the only one, so it is moved into place again and the paths saved inside it are updated. Copy anything you need out of the renamed folder afterwards.

   Do not copy a whole folder over the other one. The chat database cannot be merged by copying, and a copied folder keeps paths that point at the folder it came from.

To stop the message without deciding, tick "Do not show this again for this folder". It is shown again if a different old folder appears.

If the old folder stays in use and never moves, something keeps it open: a `biorouter` command line session, an extension it started, or a program from the earlier release. Quit them, then start the desktop app again. The daemon log names the step that waited.

#### Removal steps

1. Stop any copies of biorouter running (CLI or GUI).

   - Check Task Manager to confirm all instances are closed.

2. Open Windows Credential Manager and delete credentials related to "biorouter".
3. Remove data directories:

   ```text
   rmdir /s /q "%APPDATA%\UCSF\biorouter"
   rmdir /s /q "%LOCALAPPDATA%\UCSF\biorouter"
   rmdir /s /q "%APPDATA%\Biorouter"
   rmdir /s /q "%LOCALAPPDATA%\Biorouter"
   ```

4. Uninstall the biorouter Desktop app from Settings > Apps (if applicable).

> **Note.** After this cleanup, if you are looking to try out a fresh install of biorouter, you can now start from the usual [install instructions](../getting-started/installation.md).

## Getting further help

Still running into issues? [Open an issue on GitHub][github-issues] where the biorouter team and community members are happy to assist.

> **Note.** If you can share a [diagnostic report](diagnostics-and-bug-reports.md#diagnostics-bundle) along with your question, it helps maintainers understand your setup and provide more targeted solutions.

## Related documentation

- [Diagnostics and bug reports](diagnostics-and-bug-reports.md) — how to generate the bundle every issue report should carry, and where to file the report.
- [Installation](../getting-started/installation.md) — the install and reinstall path several fixes above end in.
- [Choosing a model provider](../getting-started/choosing-a-model-provider.md) — provider setup, including Ollama and its current default models.
- [Environment variables](../configuration/environment-variables.md): `BIOROUTER_DISABLE_KEYRING`, `BIOROUTER_TERMINAL`, the default worker model, and provider retry tuning.
- [Secret storage](../security/secret-storage.md) — what biorouter puts in the system keychain and how the plaintext fallback works.
- [Dictation surfaces](../dictation/surfaces.md#message-catalog): every dictation message, where it appears and what it means.
- [Dictation test checklist](../releases/dictation-test-checklist.md): the microphone checks per operating system that a release passes.

[github-issues]: https://github.com/BaranziniLab/biorouter/issues
[installation]: ../getting-started/installation.md
[biorouterhints]: ../agent-loop/context-engineering.md
[configure-llm-provider]: ../getting-started/choosing-a-model-provider.md
[extensions-directory]: ../extensions/extensions-and-skills-guide.md#installing-from-the-baam-marketplace
