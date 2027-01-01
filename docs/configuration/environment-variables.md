# Environment variables

> **What this is.** The grouped reference of every environment variable that customizes biorouter's behaviour, from provider selection through observability, workflow discovery, and test isolation.
> **Status:** Current.
> **Audience:** end users

Environment variables are the per-invocation form of biorouter's settings: they override anything set in the [configuration files](config-file-reference.md), so you can change a model, a permission mode, or a data directory for one command without editing YAML. This page lists them by the subsystem they affect.

> **Note.** The `**Examples**` command blocks throughout this page were lost during the 2026-05 docs-site-to-markdown migration; several sections retain only the captions of the examples that used to follow. The tables are complete and authoritative — treat a missing example block as missing, not as an indication that the variable is unused.

## Contents

- [Model configuration](#model-configuration)
- [Session management](#session-management)
- [Tool configuration](#tool-configuration)
- [Security configuration](#security-configuration)
- [Browser access](#browser-access)
- [Observability](#observability)
- [Workflow configuration](#workflow-configuration)
- [Experimental features](#experimental-features)
- [Development and testing](#development-and-testing)
- [Variables controlled by biorouter](#variables-controlled-by-biorouter)
- [Variables documented elsewhere](#variables-documented-elsewhere)
- [Precedence and caveats](#precedence-and-caveats)

## Model configuration

These variables control the [language models](../getting-started/choosing-a-model-provider.md) and their behaviour.

### Basic provider configuration

These are the minimum variables required to get started with biorouter.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_PROVIDER` | Specifies the large language model (LLM) provider to use | [See available providers](../getting-started/choosing-a-model-provider.md) | None (must be configured) |
| `BIOROUTER_MODEL` | Specifies which model to use from the provider | Model name (e.g. `"gpt-4"`, `"claude-sonnet-4-20250514"`) | None (must be configured) |
| `BIOROUTER_TEMPERATURE` | Sets the [temperature](https://medium.com/@kelseyywang/a-comprehensive-guide-to-llm-temperature-%EF%B8%8F-363a40bbc91f) for model responses | Float between 0.0 and 1.0 | Model-specific default |

### Advanced provider configuration

These variables are needed when using custom endpoints, enterprise deployments, or specific provider implementations.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_PROVIDER__TYPE` | The specific type/implementation of the provider | [See available providers](../getting-started/choosing-a-model-provider.md) | Derived from `BIOROUTER_PROVIDER` |
| `BIOROUTER_PROVIDER__HOST` | Custom API endpoint for the provider | URL (e.g. `"https://api.openai.com"`) | Provider-specific default |
| `BIOROUTER_PROVIDER__API_KEY` | Authentication key for the provider | API key string | None |

### Default worker model

These variables choose the default worker model: the model a [subagent](../agent-loop/subagents.md#model-control) runs on when the agent names none, typically a lighter or more token-efficient model than the chat's own. Both must be set for it to apply; with either unset, subagents run on the chat's model. A model the agent names for a subagent always wins. The desktop app sets them from **Models > In use > Default worker model**, and `biorouter configure` from Settings, then Default Worker Model.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_WORKER_PROVIDER` | Provider of the default worker model | [See available providers](../getting-started/choosing-a-model-provider.md) | None (subagents use the chat's model) |
| `BIOROUTER_WORKER_MODEL` | Name of the default worker model | Model name (e.g. `"gpt-4o-mini"`) | None (subagents use the chat's model) |

A subagent always runs at its chat's privacy tier. When the default worker model would cross it (a public model under a private chat, or a private model under a public one), or when it is a decision model or cannot be started, the subagent runs on the chat's model and the agent is told why. The spawn is never refused because of the default.

The default worker model replaced lead/worker mode, and the `BIOROUTER_LEAD_*` variables are retired. A lead/worker setup in your [configuration file](config-file-reference.md) is carried across once, when `biorouterd` or the command line tool first starts on this version: the lead model becomes `BIOROUTER_PROVIDER` / `BIOROUTER_MODEL` (the model new chats start on), the old `BIOROUTER_PROVIDER` / `BIOROUTER_MODEL` become the default worker model, and every `BIOROUTER_LEAD_*` key is removed. With `BIOROUTER_LEAD_TURNS` at `0` the worker answered every turn, so it stays the model new chats start on. A `BIOROUTER_LEAD_MODEL` set only in the environment is ignored, with a warning in the log.

### Planning mode configuration

These variables control biorouter's planning functionality.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_PLANNER_PROVIDER` | Specifies which provider to use for planning mode | [See available providers](../getting-started/choosing-a-model-provider.md) | Falls back to `BIOROUTER_PROVIDER` |
| `BIOROUTER_PLANNER_MODEL` | Specifies which model to use for planning mode | Model name (e.g. `"gpt-4"`, `"claude-sonnet-4-20250514"`) | Falls back to `BIOROUTER_MODEL` |

### Local model providers

The two local providers read these from the environment or from `config.yaml`, and an
environment variable wins. The provider's settings form (**Models** > **Chat models**) shows only some of them: `OLLAMA_HOST`, `OLLAMA_TIMEOUT` and `OLLAMA_NUM_CTX` for
Ollama, and `LLAMACPP_PORT`, `LLAMACPP_CONTEXT_SIZE`, `LLAMACPP_TIMEOUT`,
`LLAMACPP_ENABLE_THINKING`, `LLAMACPP_EXTERNAL_HOST` and `LLAMACPP_HF_TOKEN` for Llama Server.
Set the rest in `config.yaml` or the environment. The form keeps `LLAMACPP_HF_TOKEN` in the
system credential store, not in `config.yaml`.

**Ollama** (`ollama`). See [context window and settings](../providers/ollama/context-window-and-settings.md).

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `OLLAMA_HOST` | The Ollama server, read as Ollama's own client reads it | Host, `host:port` or URL (a bare host means port 11434) | `localhost` |
| `OLLAMA_TIMEOUT` | Seconds of silence before a request is abandoned (silence, not the whole reply); never retried | Integer | 600 |
| `OLLAMA_NUM_CTX` | The context window Biorouter asks for, capped at the model's trained window | Integer (tokens) | 131072 with 64 GiB or more of GPU-addressable memory, else 65536 |
| `OLLAMA_KEEP_ALIVE` | How long the model stays loaded after a request | Duration (`30m`) or seconds (`-1` keeps it loaded) | `30m` |
| `OLLAMA_THINK` | What Normal effort sends as `think`, for models that can think | `true`, `false`, or a level the model declares | The model's own default |

**Llama Server** (`llamacpp`). See the [Llama Server model catalog](../providers/llama-server/model-catalog.md).

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `LLAMACPP_CONTEXT_SIZE` | The context window the sidecar allocates | Integer (tokens); `0` means automatic | `0`: 131072 with 48 GiB or more of GPU-addressable memory, else 65536 |
| `LLAMACPP_TIMEOUT` | Seconds of silence before a request is abandoned; never retried | Integer; `0` means automatic | `0`: 600, or 3600 on a machine without GPU acceleration |
| `LLAMACPP_ENABLE_THINKING` | Whether Normal effort thinks, and the server's default | `true`, `false` | `false` |
| `LLAMACPP_PARALLEL` | Requests the server runs at once | Integer | 1 |
| `LLAMACPP_SPEC_TYPE` | Speculative decoding type | A llama.cpp `--spec-type` value, or `none` | Each model's own default (`ngram-simple`) |
| `LLAMACPP_EXTRA_ARGS` | Extra `llama-server` flags; only performance and sampling flags are accepted, anything else is dropped with a warning | Space-separated flags | None |
| `LLAMACPP_HF_TOKEN` | A Hugging Face token passed to the server for downloads; no other token reaches it | Token | None |
| `LLAMACPP_PORT` | The port the sidecar listens on (loopback only) | Integer | 11543 |
| `LLAMACPP_STARTUP_TIMEOUT` | Seconds a start (including a first download) may make no progress | Integer | 3600 |
| `LLAMACPP_EXTERNAL_HOST` | Use a llama-server you run yourself instead of the sidecar | `http` or `https` URL | None |
| `BIOROUTER_LLAMACPP_BIN` | The `llama-server` binary to run instead of the bundled one | Path | The bundled binary |

### Provider retries

Configurable retry parameters for LLM providers.

#### AWS Bedrock

| Variable | Purpose | Default |
|---------------------|-------------|---------|
| `BEDROCK_MAX_RETRIES` | The max number of retry attempts before giving up | 6 |
| `BEDROCK_INITIAL_RETRY_INTERVAL_MS` | How long to wait (in milliseconds) before the first retry | 2000 |
| `BEDROCK_BACKOFF_MULTIPLIER` | The factor by which the retry interval increases after each attempt | 2 (doubles every time) |
| `BEDROCK_MAX_RETRY_INTERVAL_MS` | The cap on the retry interval in milliseconds | 120000 |
| `BEDROCK_OPERATION_TIMEOUT_SECS` | How long one attempt may wait for a reply to begin, in seconds, on both Amazon Bedrock and Versa Bedrock. `0` removes the limit. See [slow replies on Bedrock](../providers/stream-faults-and-empty-replies.md#slow-replies-on-bedrock) | Sized to the reply, 300 to 1200 |
| `BEDROCK_PROMPT_CACHING` | Send Converse prompt-caching checkpoints for the Claude models AWS lists for prompt caching, on both Amazon Bedrock and Versa Bedrock. `false` turns them off | true |

#### Databricks

| Variable | Purpose | Default |
|---------------------|-------------|---------|
| `DATABRICKS_MAX_RETRIES` | The max number of retry attempts before giving up | 3 |
| `DATABRICKS_INITIAL_RETRY_INTERVAL_MS` | How long to wait (in milliseconds) before the first retry | 1000 |
| `DATABRICKS_BACKOFF_MULTIPLIER` | The factor by which the retry interval increases after each attempt | 2 (doubles every time) |
| `DATABRICKS_MAX_RETRY_INTERVAL_MS` | The cap on the retry interval in milliseconds | 30000 |

## Session management

These variables control how biorouter manages conversation sessions and context.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_CONTEXT_STRATEGY` | Controls how biorouter handles context-limit-exceeded situations | `"summarize"`, `"truncate"`, `"clear"`, `"prompt"` | `"prompt"` (interactive), `"summarize"` (headless) |
| `BIOROUTER_MAX_TURNS` | Maximum number of turns allowed without user input | A whole number: `0` means Unlimited; a positive number sets a limit. Invalid values are ignored with a warning | 0 (Unlimited) |
| `BIOROUTER_MAX_TOOL_CALLS` | Maximum number of tool calls allowed without user input | A whole number: `0` means Unlimited; a positive number sets a limit. Invalid values are ignored | 0 (Unlimited) |
| `BIOROUTER_RUN_EFFORT` | Reasoning effort for a [`biorouter run`](../cli/command-reference.md#run-options) without `--interactive`, which has nobody to type `/effort`. An interactive session ignores it | `quick`, `normal`, `deep`, or `low`, `medium`, `high`. A value that names no effort is ignored with a warning | The session's effort (Normal) |
| `BIOROUTER_SUBAGENT_MAX_TURNS` | Sets the maximum turns a [subagent](../agent-loop/subagents.md) may take. One that reaches it stops and reads as incomplete | Integer (e.g. 25) | 25 |
| `BIOROUTER_SYSTEM_PROMPT_FILE_PATH` | A prompt file that stands in for Biorouter's stock system prompt in CLI sessions (`biorouter session`, `run`, `term run`, `bench`). The file is a template with the same variables as the stock prompt. See [Custom system prompts](../agent-loop/custom-system-prompts.md) | Path to a UTF-8 text file | Unset |
| `BIOROUTER_SYSTEM_PROMPT_OVERRIDE_MODE` | How the file above is applied. `compose` keeps Biorouter's core after the file: the tool roster with each capability's and extension's instructions, the task rules, what the tool-output frame means, and the safety rules. `replace` sends the file alone, as before 1.94.6. Any other value prints a warning and composes | `"compose"`, `"replace"` | `"compose"` |
| `CONTEXT_FILE_NAMES` | Specifies custom filenames for hint/context files | JSON array of strings (e.g. `["CLAUDE.md", ".biorouterhints"]`) | `[".biorouterhints"]` |
| `BIOROUTER_CLI_THEME` | [Theme](../cli/command-reference.md#themes) for CLI response markdown | `"light"`, `"dark"`, `"ansi"` | `"ansi"` |
| `BIOROUTER_RANDOM_THINKING_MESSAGES` | Controls whether to show amusing random messages during processing | `"true"`, `"false"` | `"true"` |
| `BIOROUTER_CLI_SHOW_COST` | Toggles display of model cost estimates in CLI output | `"true"`, `"1"` (case insensitive) to enable | false |
| `BIOROUTER_AUTO_COMPACT_THRESHOLD` | Default share of the model's context window at which chats summarize earlier messages | Float between 0.0 and 1.0 (disabled at 0.0) | 0.8 |
| `BIOROUTER_AUTO_COMPACT_MAX_TOKENS` | Optional token ceiling. When configured, the trigger is the lower of this count and the chat's threshold | Whole number of tokens. `0` removes the ceiling | Unset |
| `BIOROUTER_LARGE_RESPONSE_TOKENS` | Largest tool result kept in the chat. A larger result is saved to a file under `.biorouter/tool-output/` in the working directory and replaced by a preview and the file's path | A whole number of tokens | 10000 |
| `BIOROUTER_LARGE_RESPONSE_PREVIEW_TOKENS` | How much of a saved tool result stays in the chat as a head and tail preview | A whole number of tokens, below the limit above | 2000 |
| `BIOROUTER_STATUS_CHECK_MIN_INTERVAL_SECONDS` | Shortest time between two identical status checks of a job that is still running. A check made sooner is held until the interval has passed (at most 120 seconds, and Stop ends the hold), never refused; a longer interval the job itself asks for wins. See [Waiting on jobs](../agent-loop/waiting-on-jobs.md) | A whole number of seconds; `0` turns the hold off | 30 |
| `BIOROUTER_TOOL_RESULT_ELISION` | Whether older, larger tool results are replaced in the model's copy of the chat by a short note naming the file that holds their full text. Your transcript keeps the full text either way | `true` or `false`; `false` sends every result in full again | true |
| `BIOROUTER_TOOL_RESULT_ELISION_PROTECT_TOKENS` | How much of the newest tool output, in estimated tokens, is always sent in full | A whole number of tokens | 40000 |
| `BIOROUTER_TOOL_RESULT_ELISION_MIN_PRUNABLE_TOKENS` | How much older tool output must be ready to replace before any is replaced. Replacing in rare batches keeps the provider's prompt cache | A whole number of tokens | 25000 |
| `BIOROUTER_TOOL_RESULT_ELISION_MIN_CHARS` | Shortest tool result that may be replaced | A whole number of characters | 1500 |
| `BIOROUTER_MONITOR_STOP_SETTLE_SECS` | How long a turn a [decision-model monitor](../agent-loop/decision-models.md#a-stop-stops-the-chats-subagents) stopped waits for the subagents that stop stopped, so their work can be collected | A whole number of seconds | 30 |

Ordinary chats have no turn or tool-call limit by default. Existing positive limits remain in effect until you change them; select **Unlimited** in Settings > Advanced > Max turns or set the value to `0`. Stop, explicit reply budgets, and loop recovery remain active. See [Long-running tasks](../agent-loop/long-running-tasks.md).

The lost example block for this section covered these scenarios:

- Automatically summarize when the context limit is reached.
- Always prompt the user to choose (the default for interactive mode).
- Set a low turn limit for step-by-step control.
- Set a moderate turn limit for controlled automation.
- Set a reasonable turn limit for production.
- Customize the subagent turn limit.
- Use multiple context files.
- Set the ANSI theme for the session.
- Disable random thinking messages for less distraction.
- Enable model cost display in the CLI.
- Automatically compact sessions when 60% of available tokens are used.

### Model context limit overrides

These variables override the default context window size (token limit) for your models. This is particularly useful when using [LiteLLM proxies](https://docs.litellm.ai/docs/providers/litellm_proxy) or custom models that do not match biorouter's predefined model patterns.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_CONTEXT_LIMIT` | Override context limit for the main model. Read from the environment Biorouter starts in, not from `config.yaml`. While it is set, the provider list (`GET /config/providers`) reports this window for every listed model of every provider, so the composer's context ring shows the window the chat compacts against | Integer (number of tokens), at least 4096 | Model-specific default or 128,000 |
| `BIOROUTER_WORKER_CONTEXT_LIMIT` | Override context limit for the [default worker model](#default-worker-model) | Integer (number of tokens) | Falls back to `BIOROUTER_CONTEXT_LIMIT` or model default |
| `BIOROUTER_PLANNER_CONTEXT_LIMIT` | Override context limit for the planner model | Integer (number of tokens) | Falls back to `BIOROUTER_CONTEXT_LIMIT` or model default |

## Tool configuration

These variables control how biorouter handles [tool execution](../security/permission-modes.md) and tool management.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_MODE` | Controls how biorouter handles tool execution | `"auto"`, `"approve"`, `"chat"`, `"smart_approve"` | `"auto"` |
| `BIOROUTER_TOOLSHIM` | Enables/disables tool call interpretation | `"1"`, `"true"` (case insensitive) to enable | false |
| `BIOROUTER_TOOLSHIM_OLLAMA_MODEL` | Specifies the model for tool call interpretation | Model name (e.g. `llama3.2`, `qwen2.5`) | System default |
| `BIOROUTER_CLI_MIN_PRIORITY` | Controls verbosity of tool output | Float between 0.0 and 1.0 | 0.0 |
| `BIOROUTER_CLI_TOOL_PARAMS_TRUNCATION_MAX_LENGTH` | Maximum length for tool parameter values before truncation in CLI output (not in debug mode) | Integer | 40 |
| `BIOROUTER_DEBUG` | Enables debug mode to show full tool parameters without truncation | `"1"`, `"true"` (case insensitive) to enable | false |
| `BIOROUTER_SEARCH_PATHS` | Additional directories to search for executables when running extensions | JSON array of paths (e.g. `["/usr/local/bin", "~/custom/bin"]`) | System `PATH` only |
| `BIOROUTER_AUTOVIS_CDN` | Retired. New [A2UI](../extensions/built-in/auto-visualiser.md) figures and reports always use [local libraries](../desktop-ui/artifact-cdn-assets.md). | ignored | offline |
| `BIOROUTER_AUTOVIS_DEBUG` | Save generated HTML to `<cache>/autovisualiser/<name>-<pid>.html` for diagnostics. Files can include the underlying data. Enable only with non-sensitive test inputs. | `"1"`, `"true"` to enable | off |

These paths are prepended to the system `PATH` when extensions execute commands, so your custom tools are found without modifying your global `PATH`.

### Foreground shell budget

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS` | Wall-clock budget for a **foreground** Developer `shell` command. When it expires the command's whole process group is killed and the call fails with an error naming the command, its elapsed time, the `background=true` alternative and the last lines it printed. The error is marked not retryable. | Whole seconds; `0` disables the watchdog | `240` |

This is deliberately shorter than the generic 300-second per-extension MCP timeout, so the shell's own error — which the model can act on — is what fires rather than an opaque transport timeout. It only applies to foreground commands: work started with `background=true` is unbounded and managed with `shell_status` / `shell_kill`. Raise it if your agents legitimately run long foreground builds; see [the Developer capability guide](../extensions/built-in/developer.md#foreground-and-background-commands).

### Enhanced code editing

These variables configure AI-powered code editing for the Developer capability's `str_replace` tool. All three variables must be set and non-empty for the feature to activate.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_EDITOR_API_KEY` | API key for the code editing model | API key string | None |
| `BIOROUTER_EDITOR_HOST` | API endpoint for the code editing model | URL (e.g. `"https://api.openai.com/v1"`) | None |
| `BIOROUTER_EDITOR_MODEL` | Model to use for code editing | Model name (e.g. `"gpt-4o"`, `"claude-sonnet-4"`) | None |

This feature works with any OpenAI-compatible API endpoint. The lost example block covered three configurations: OpenAI, Anthropic via an OpenAI-compatible proxy, and a local model.

## Security configuration

These variables control security-related features.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_ALLOWLIST` | Controls which extensions can be loaded | URL for the allowed-extensions list | Unset |
| `BIOROUTER_DISABLE_KEYRING` | Disables the system keyring for secret storage | Set to any value (e.g. `"1"`, `"true"`, `"yes"`) to disable. The actual value does not matter, only whether the variable is set. | Unset (keyring enabled) |

> **Note.** When the keyring is disabled, secrets are stored here:
>
> * macOS/Linux: `~/.config/biorouter/secrets.yaml`
> * Windows: `%APPDATA%\UCSF\biorouter\config\secrets.yaml`
>
> The system keychain is then not read at all, so a key saved in the desktop app's Settings reads
> as missing; the error names the file it read and how to reach the key. See
> [A missing key while the keychain is turned off](../security/secret-storage.md#a-missing-key-while-the-keychain-is-turned-off).

### Shell sandbox, checkpoints and project hooks

These were read only from the environment. Each one can now also be set in `config.yaml` under
the same name, and the variable still wins when it is set.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_SHELL_SANDBOX` | Runs Developer shell commands inside the operating system's sandbox | `strict` (refuse a command when no sandbox works), `auto` (the best sandbox available), `off` | `off` |
| `BIOROUTER_SHELL_SANDBOX_BACKEND` | Which sandbox runs shell commands on Linux. Read once, when Developer starts, so a change applies after a restart | `auto`, `landlock`, `bubblewrap` | `auto` |
| `BIOROUTER_SHELL_SANDBOX_NETWORK` | Lets sandboxed shell commands reach the network | `true`, `false` | `false` |
| `BIOROUTER_CHECKPOINTS` | Saves a restorable copy of files before tools change them, for new chats | `true`, `false` | `false`, or `true` when `ALPHA` is set |
| `BIOROUTER_ALLOW_PROJECT_HOOKS` | Runs the hooks a project's own folder declares, for new chats. See [Hooks reference](../agent-loop/hooks/hooks-reference.md) | `true`, `false` | the `hooks` section's `allow_project_hooks` |

Loosening one of these through `POST /config/upsert` or `/config/remove` (switching the sandbox
off, letting it reach the network, switching checkpoints off, allowing project hooks) needs proof
the person made the change. Tightening one does not. The same holds for the settings that would
empty checkpoints without switching them off (`BIOROUTER_CHECKPOINT_IGNORE`, and lowering
`BIOROUTER_CHECKPOINT_MAX_FILE_MB` or `BIOROUTER_CHECKPOINT_MAX_TREE_MB`), and for the caps that
moved out of the environment at the same time, such as `BIOROUTER_SUBAGENT_MAX_CONCURRENT` and
`BIOROUTER_HTTP_TIMEOUT_SECS`. The [settings reference](settings-reference.md) lists them all. A
value is judged as its reader parses it, so text such as `" 2"`, which a reader cannot parse and
reads as its default, counts as loosening.

#### What `config.yaml` does not protect

The agent's own tools can write `config.yaml`: the text editor, and a shell command whose working
folder holds the file, even inside the sandbox. So the shell sandbox treats a value read from
`config.yaml` with care. Tightening it (a stricter mode, the network denied) applies to the next
command. Loosening it (`auto` or `off` after `strict`, `off` after `auto`, the network allowed)
applies only after Biorouter restarts, and the daemon's log says when a looser value is waiting.
The Linux backend is read once, when Developer starts, so any change to it waits for a restart:
a backend the computer cannot run would turn `auto` into no sandbox at all.
The environment variable is never held back, and it still wins over `config.yaml`.

The file itself is not guarded, so a write there can loosen any of these settings for the next
start without asking the person, as a global hook written into the same file could already run a
command outside the sandbox. When the sandbox or checkpoints must not change, set the environment
variable instead: no tool can change it for a running Biorouter, and it wins. The variable can only
allow project hooks, so to forbid them for good use a
[managed policy](../security/managed-policy.md).

## Browser access

These variables control what `biorouterd` serves to a web browser. Both are set for you by
[`biorouter serve`](../deployment/browser-access.md) on the daemon it starts — set them yourself
only when you run `biorouterd` directly, or from a service unit where the token has to survive a
restart.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_SERVE_UI` | Directory holding the built browser interface for the daemon to serve. When it is unset the daemon serves no interface and answers only its API, which is what the desktop app wants — Electron loads the interface itself. `biorouter serve` sets it on the daemon it starts, and reads it as well: without `--web-dir`, which takes precedence, a non-blank value is the directory `serve` uses, and one with no `index.html` stops `serve` with an error rather than being skipped. | Path to a directory containing an `index.html` | Unset (no interface served) |
| `BIOROUTER_BROWSER_TOKEN` | The access token a browser presents to be handed the interface. Opening the address exchanges it for a session cookie — every time it is presented, until the daemon stops; it is not single-use — and it authenticates nothing else. When it is unset no token is required, which is only correct for a loopback bind — `biorouter serve` refuses to expose an untokened port. `biorouter serve` **reads it as well**: without `--token`, which takes precedence, a non-blank value (trimmed) is the token it uses and hands the daemon, and the banner says the token came from here, without printing it (`--print-url` prints it; `biorouter serve url` shows the whole address to the account running `serve`). With nothing named, `serve` mints one per launch. `--no-token` removes it from the daemon's environment, so a token this shell exports cannot leave the daemon demanding one the printed address does not carry. | Token string (`biorouter serve` mints 64 hexadecimal characters) | Unset (no token required) |
| `BIOROUTER_SERVE_UPDATE_FEED_URL` | Where a `biorouter serve` daemon reads releases for its browser update ([SD-19](../deployment/serve-decisions.md#sd-19-the-person-on-the-page-updates-serve-and-it-comes-back-on-the-same-address)): a mirror, or a test's local feed, serving `latest` and `tags/v<version>` documents in the shape of GitHub's release API. Read once when the daemon starts, from the environment `serve` runs in. A value that is not `https`, or `http` on this machine, turns browser updates off and logs why. | URL | Unset (GitHub's release API for BaranziniLab/biorouter) |
| `BIOROUTER_SERVE_SUPERVISOR` | Set by `biorouter serve` (Unix only) on the daemon it starts, to `restart-v1`: `serve` restarts the daemon when it exits with status 75 after installing an update. A daemon without it never offers a browser update. Not for setting by hand. | `restart-v1` | Unset |
| `BIOROUTER_SERVE_RESUME` | Set by `biorouter serve` on itself when it restarts in place after an update: the path of a record, readable by its account alone and deleted on read, carrying the launch token and approval digests across. Never passed to the daemon. Not for setting by hand. | Path | Unset |

> **Warning.** `BIOROUTER_BROWSER_TOKEN` is a credential. Put it in a file readable only by the
> service user rather than on a command line, where `ps` shows it to every user on the host.

## Observability

Beyond biorouter's built-in logging system, you can export telemetry to external observability platforms for advanced monitoring, performance analysis, and production insights.

### OpenTelemetry protocol (OTLP)

Configure biorouter to export traces and metrics to any OTLP-compatible observability platform. OTLP is the standard protocol for sending telemetry collected by [OpenTelemetry](https://opentelemetry.io/docs/). When configured, biorouter exports telemetry asynchronously and flushes on exit.

| Variable | Purpose | Values | Default |
|----------|---------|--------|---------|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | OTLP endpoint URL | URL (e.g. `http://localhost:4318`) | None |
| `OTEL_EXPORTER_OTLP_TIMEOUT` | Export timeout in milliseconds | Integer (ms) | `10000` |

Reach for OTLP when you are:

- Diagnosing slow tool execution or LLM response times.
- Understanding intermittent failures across multiple sessions.
- Monitoring biorouter performance in production or CI/CD environments.
- Tracking usage patterns, costs, and resource consumption over time.
- Setting up alerts for performance degradation or high error rates.

### Langfuse integration

These variables configure the Langfuse integration for observability.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `LANGFUSE_PUBLIC_KEY` | Public key for Langfuse integration | String | None |
| `LANGFUSE_SECRET_KEY` | Secret key for Langfuse integration | String | None |
| `LANGFUSE_URL` | Custom URL for Langfuse service | URL string | Default Langfuse URL |
| `LANGFUSE_INIT_PROJECT_PUBLIC_KEY` | Alternative public key for Langfuse | String | None |
| `LANGFUSE_INIT_PROJECT_SECRET_KEY` | Alternative secret key for Langfuse | String | None |

## Workflow configuration

These variables control workflow discovery and management.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_WORKFLOW_PATH` | Additional directories to search for workflows | Colon-separated paths on Unix, semicolon-separated on Windows | None |
| `BIOROUTER_WORKFLOW_SCAN_WORKING_DIR` | Also list workflows found loose in the working directory root. Off by default: listing would otherwise open every top-level `.yaml`/`.json` in whatever directory a session points at. Running a workflow *by name* searches the working directory either way | `"1"`, `"true"`, `"yes"`, `"on"` to enable | false |
| `BIOROUTER_WORKFLOW_GITHUB_REPO` | GitHub repository to search for workflows | Format: `"owner/repo"` (e.g. `"BaranziniLab/biorouter-workflows"`) | None |
| `BIOROUTER_WORKFLOW_RETRY_TIMEOUT_SECONDS` | Global timeout for workflow success check commands | Integer (seconds) | Workflow-specific default |
| `BIOROUTER_WORKFLOW_ON_FAILURE_TIMEOUT_SECONDS` | Global timeout for workflow `on_failure` commands | Integer (seconds) | Workflow-specific default |

## Experimental features

These variables enable features that are in active development. They may change or be removed in future releases — use them with caution in production environments.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `ALPHA_FEATURES` | Enables experimental alpha features&mdash;check the feature docs to see if this flag is required | `"true"`, `"1"` (case insensitive) to enable | false |

```bash
# Enable for a single session
ALPHA_FEATURES=true biorouter session
```

## Development and testing

These variables are primarily used for developing, testing, and debugging biorouter itself.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_PATH_ROOT` | Override the root directory for all biorouter data, config, state, and cache files | Absolute path to a directory; a blank value counts as unset | Platform-specific defaults |
| `BIOROUTER_DEVELOPER_RUN_DIR` | Folder where the Developer extension records its running background jobs, so that a later Biorouter process can stop the jobs a crashed one left running. Tests and measurement kits point it at a scratch folder | Path to a directory; a blank value counts as unset | `<data>/developer/run` |

Default locations. There is no single root: config, data, state, and cache resolve separately, and `biorouter info` prints the ones your machine is using.

- macOS and Linux: config `~/.config/biorouter`, data `~/.local/share/biorouter`, state `~/.local/state/biorouter`, cache `~/.cache/biorouter`
- Windows: config `%APPDATA%\UCSF\biorouter\config`, data `%APPDATA%\UCSF\biorouter\data` (there is no separate state directory, so state and logs go under data), and cache `%LOCALAPPDATA%\UCSF\biorouter\cache`

Earlier releases kept these folders under a different author folder on Windows. The daemon (`biorouterd`, which the desktop app starts) moves them to the folders above as it starts, both the `%APPDATA%` one and the `%LOCALAPPDATA%` one, and updates the paths saved inside (extension commands, chats, knowledge bases, schedules). The command line tool never moves them. While any other Biorouter program is using the earlier folder (a command line session, an extension, or a program from the earlier release with a file open), the move waits for a later start and the earlier folder stays in use until then. If both folders exist, the new one is used, the earlier one is left as it was, and the desktop app says so; see [two folders after an update](../troubleshooting/common-problems-and-fixes.md#two-folders-after-an-update). Nothing is moved while `BIOROUTER_PATH_ROOT` is set.

When set, biorouter creates `config/`, `data/`, `state/`, and `cache/` subdirectories under the specified path. This is useful for isolating test environments, running multiple configurations, or CI/CD pipelines. The model store Llama Server shares with Ollama (`OLLAMA_MODELS`, or `~/.ollama/models`) stays where it is.

The other stores follow the root as well, among them the Developer extension's records of running background jobs (`data/developer/run`), the undo history (`config/developer_undo`), the web and document cache (`cache/computer_controller`, which the `cache` tool's clear removes), and figure debug dumps (`cache/autovisualiser`, written only with `BIOROUTER_AUTOVIS_DEBUG`). They resolve through `app_dir` (`crates/biorouter-mcp/src/paths.rs:209`), which `the_mcp_app_dirs_agree_with_paths` (`crates/biorouter/tests/path_resolver_agreement.rs:592`) holds to the config and data folders the rest of Biorouter uses, and to `<root>/cache` for the cache. The root's global `config/.biorouterignore` is read first and the person's own global file after it, so a run under a root adds its own rules and keeps the person's (see [Secret guard](../security/secret-guard.md)).

Every Rust test binary sets this variable for itself before `main`, so `cargo test` needs no root of yours; see [Test binaries run in a throwaway app folder](../testing/test-binary-sandbox.md).

```bash
# Isolated environment for a single command
BIOROUTER_PATH_ROOT="/tmp/biorouter-isolated" biorouter run --workflow my-workflow.yaml

# CI/CD usage
BIOROUTER_PATH_ROOT="$(mktemp -d)" biorouter run --workflow integration-test.yaml

# Use with developer tools
BIOROUTER_PATH_ROOT="/tmp/biorouter-test" ./scripts/biorouter-db-helper.sh status
```

## Variables controlled by biorouter

biorouter sets these automatically during command execution.

| Variable | Purpose | Values | Default |
|----------|---------|---------|---------|
| `BIOROUTER_TERMINAL` | Indicates that a command is being executed by biorouter, enabling customized shell behaviour | `"1"` when set | Unset |

### Customizing shell behaviour

Sometimes you want biorouter to use different commands or have different shell behaviour than your normal terminal usage. For example, you might want biorouter to use a different tool, prevent biorouter from running `git commit`, or block long-running development servers that could hang the AI agent. This is most useful with the biorouter CLI, where shell commands are executed directly in your terminal environment.

How it works:

1. When biorouter runs commands, `BIOROUTER_TERMINAL` is automatically set to `"1"`.
2. Your shell configuration detects this and changes behaviour, while your normal terminal usage stays unchanged.

```bash
# In ~/.zshenv (for zsh users) or ~/.bashrc (for bash users)

# Block git commit when run by biorouter
if [[ -n "$BIOROUTER_TERMINAL" ]]; then
  git() {
    if [[ "$1" == "commit" ]]; then
      echo "❌ BLOCKED: git commit is not allowed when run by biorouter"
      return 1
    fi
    command git "$@"
  }
fi
```

```bash
# Guide biorouter toward better tool choices
if [[ -n "$BIOROUTER_TERMINAL" ]]; then
  alias find="echo 'Use rg instead: rg --files | rg <pattern> for filenames, or rg <pattern> for content search'"
fi
```

## Variables documented elsewhere

Some user-facing variables are not listed above and are documented on their own feature pages:

- The auto-update feed override `BIOROUTER_UPDATE_FEED_URL` — see the [auto-update test checklist](../releases/auto-update-test-checklist.md).

## Precedence and caveats

- Environment variables take precedence over configuration files.
- The shell sandbox, checkpoints, project hooks and the tunables listed with them in the [settings reference](settings-reference.md) were read only from the environment until they moved into `config.yaml`. Each is read from its variable first, exactly as before, and from `config.yaml` only when the variable is unset.
- For security-sensitive variables such as API keys, prefer the system keyring over environment variables.
- Some variables require restarting biorouter to take effect.
- In planning mode, if planner-specific variables are not set, biorouter falls back to the main model configuration.

## Related documentation

- [Configuration file reference](config-file-reference.md) — the persistent YAML form of most settings on this page, and the file these variables override.
- [Secret storage](../security/secret-storage.md) — why `BIOROUTER_DISABLE_KEYRING` exists and what changes when you set it.
- [Test binaries run in a throwaway app folder](../testing/test-binary-sandbox.md): how `cargo test` sets `BIOROUTER_PATH_ROOT` for every test binary.
- [Permission modes](../security/permission-modes.md) — what each `BIOROUTER_MODE` value permits.
- [biorouter CLI command reference](../cli/command-reference.md) — the commands these variables modify, including themes and slash commands.
- [Reaching Biorouter from a browser](../deployment/browser-access.md) — what `BIOROUTER_SERVE_UI` and `BIOROUTER_BROWSER_TOKEN` do in practice, and the command that sets them.
- [Choosing a model provider](../getting-started/choosing-a-model-provider.md) — the provider names and model IDs the provider variables expect.
- [Usage limits](../agent-loop/usage-limits.md): the monthly and default per-chat limits, which live in the `usage` section of `config.yaml` and have no environment variable.
