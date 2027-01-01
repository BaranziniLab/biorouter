# Settings reference

> **What this is.** Every Biorouter setting a chat can read, generated from the settings registry: its id, where it lives, its values and what a change from a chat needs.
> **Status:** Current. Generated; do not edit by hand.
> **Audience:** end users, and developers adding a setting

This page is written by `ui/desktop/scripts/generate-settings-registry.mjs` from `crates/biorouter/src/settings/registry.json`, and `npm run check:settings-registry` fails when it is stale. To add or change a setting, edit the registry and run `npm run settings-registry` in `ui/desktop`. The daemon's census tests require every configuration key the code reads to be listed in the registry or left out on purpose with a reason.

A chat reads and changes these settings with the [Settings capability](../extensions/built-in/settings.md); [changing settings from a chat](../agent-loop/changing-settings-from-a-chat.md) explains what each kind of change needs and when it applies. The **Approval** column says what a change made from a chat needs: `direct` applies at once; `needs approval`, or a direction such as `raising needs approval`, shows a card the person accepts, and `and sign-in` adds the computer's own password prompt; `use` names the tool that makes the change instead; and `only the person` means a chat can point at the control but never change it. **Class** is the sensitivity class: C cosmetic, V convenience, P permission, $ spending, X core behaviour, D destructive.

## Contents

- [Appearance](#appearance) (3): theme, palette, text size
- [Layout](#layout) (6): sidebar, chat list, summary panel
- [Display](#display) (3): links, spellcheck, costs
- [General](#general) (9): menu bar, Dock, sleep, tabs
- [Approvals](#approvals) (9): mode, tool permissions, turn limits
- [Safety](#safety) (43): guardrails, stop rules
- [Capabilities](#capabilities) (19): what new chats start with
- [Contexts](#contexts) (11): contexts, auto-compaction
- [App SDK](#app-sdk) (5): application guardrails
- [Dictation](#dictation) (14): speech input
- [Dictionary](#dictionary) (2): agent's terms, learning words
- [Usage and cost](#usage-and-cost) (2): spending limits
- [Privacy](#privacy) (4): privacy tiers, mixing
- [This chat](#this-chat) (3): effort, compaction, limit
- [Terminal](#terminal) (13): classic CLI
- [Advanced](#advanced) (82): agent loop tunables
- [Elsewhere](#elsewhere) (35): owned by other tools

## Appearance

Area `appearance`: theme, palette, text size.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `appearance.theme` | **Theme**. Light, dark, or follow the system's appearance. Settings > Appearance. | `light`, `dark`, `system` | `system` | the app's `theme` | C | direct |
| `appearance.palette` | **Color palette**. The colours the app is drawn in. Settings > Appearance. | `parchment`, `alma-mater`, `roche-limit` | `parchment` | the app's `theme_family` | C | direct |
| `appearance.text_size` | **Text size**. How large the app's text is drawn. Settings > Advanced > Text size. | `small`, `standard`, `large` | `standard` | the app's `biorouter:text-size` | C | direct |

## Layout

Area `layout`: sidebar, chat list, summary panel.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `layout.sidebar_width` | **Sidebar width**. How wide the sidebar is, as dragging its edge sets it. | 216 to 360, px | `260` | the app's `biorouter:sidebar-width` | C | direct |
| `layout.sidebar_open` | **Sidebar open**. Whether the sidebar is shown or collapsed (Command-B). | `true`, `false` | on | the app's `sidebar_state` | C | direct |
| `layout.chat_list_group` | **Group chats by**. How the sidebar's chat list is grouped. | `date`, `folder`, `none` | `date` | the app's `biorouter:sidebar-chat-view` (`groupBy`) | C | direct |
| `layout.chat_list_sort` | **Sort chats by**. The order of the sidebar's chat list. | `activity`, `created`, `name` | `activity` | the app's `biorouter:sidebar-chat-view` (`sortBy`) | C | direct |
| `layout.summary_panel` | **Chat summary panel**. Whether a chat shows its summary panel beside the conversation. | `true`, `false` | off | the app's `biorouter:summary-rail` | C | direct |
| `layout.home_usage_range` | **Home usage range**. The time span Home's usage card shows. | `1y`, `30d`, `7d` | `1y` | the app's `biorouter-home-usage-range` | C | direct |

## Display

Area `display`: links, spellcheck, costs.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `display.open_links_in` | **Open links in**. Where a link in a chat opens. Settings > Chats. | `biorouter`, `default` | `biorouter` | the app's `biorouter:open-links-in` | V | direct |
| `display.spellcheck` | **Spellcheck**. Underline misspelled words while typing. Settings > Chats. | `true`, `false` | on | `settings.json` (`spellcheckEnabled`) | C | direct |
| `display.show_costs` | **Show costs**. Show what each chat has cost under its composer. Settings > Chats. | `true`, `false` | on | the app's `show_pricing` | C | direct |

## General

Area `general`: menu bar, Dock, sleep, tabs.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `general.menu_bar_icon` | **Show in menu bar**. Keep Biorouter's icon in the menu bar or tray. One of menu bar and Dock stays on. Settings > On this Mac. | `true`, `false` | on | `settings.json` (`showMenuBarIcon`) | C | direct |
| `general.dock_icon` | **Show in Dock**. Keep Biorouter in the Dock (macOS). One of menu bar and Dock stays on. Settings > On this Mac. | `true`, `false` | on | `settings.json` (`showDockIcon`) | C | direct |
| `general.prevent_sleep` | **Prevent sleep while running**. Keep the computer awake while a chat is working. Settings > On this Mac. | `true`, `false` | off | `settings.json` (`enableWakelock`) | V | direct |
| `general.never_open_tabs` | **Never open tabs automatically**. An agent announces a chat it starts instead of opening a tab for it. Settings > Chats > Open tabs automatically. | `true`, `false` | off | `WORKSPACE_ANNOUNCE_ONLY` in `config.yaml` | V | direct |
| `general.open_subagent_tabs` | **Open subagent tabs automatically**. Open a tab for each subagent a chat starts. Settings > Chats > Open tabs automatically. | `true`, `false` | off | `BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS` in `config.yaml` | V | direct |
| `general.external_server` | **Use external server**. Point the app at a Biorouter server you started elsewhere. Settings > Advanced > Use external server. | `true`, `false` | off | `settings.json` (`externalBiorouterd.enabled`) | X | only the person |
| `general.external_server_url` | **Server URL**. The address of the external server. Settings > Advanced > Use external server. |  |  | `settings.json` (`externalBiorouterd.url`) | X | only the person |
| `general.external_server_secret` | **Server secret**. The external server's secret, typed by you. Settings > Advanced > Use external server. |  |  | `settings.json` (`externalBiorouterd.secret`) | X | only the person |
| `general.external_server_user_action` | **Server user action proof**. The external server's proof of a person, typed by you. Settings > Advanced > Use external server. |  |  | `settings.json` (`externalBiorouterd.userActionKey`) | X | only the person |

## Approvals

Area `approvals`: mode, tool permissions, turn limits.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `approvals.mode` | **Approval mode**. When Biorouter asks before running a tool. Settings > Chats > Approval mode. | `chat`, `approve`, `smart_approve`, `auto` | `auto` | `BIOROUTER_MODE` in `config.yaml` | P | toward `auto` needs approval |
| `approvals.tool_permission` | **Tool permission**. Whether one tool always runs, asks first, or never runs (Manual and Smart modes). Settings > Advanced > Tool permissions. | `never_allow`, `ask_before`, `always_allow` |  | tool permissions | P | toward `always_allow` needs approval |
| `approvals.smart_permission` | **Smart approval tool permission**. How Smart mode treats one tool. Settings > Advanced > Tool permissions. | `never_allow`, `ask_before`, `always_allow` |  | Smart approval permissions | P | toward `always_allow` needs approval |
| `approvals.max_turns` | **Max turns**. How many turns a chat may take on one request before it stops. 0 is unlimited. Settings > Advanced > Max turns. | 0 or more, turns, 0 means unlimited | `0` | `BIOROUTER_MAX_TURNS` in `config.yaml` | $ | raising or 0 needs approval |
| `approvals.max_tool_calls` | **Max tool calls**. How many tool calls one reply may make before it stops. 0 is unlimited. Settings > Advanced > Tool permissions. | 0 or more, tool calls, 0 means unlimited | `0` | `BIOROUTER_MAX_TOOL_CALLS` in `config.yaml` | $ | raising or 0 needs approval |
| `approvals.reply_budget_seconds` | **Reply time budget**. Seconds one reply may run before it is asked to wrap up. 0 is unlimited. Settings > Advanced > Tool permissions. | 0 to 604800, seconds, 0 means unlimited | `0` | `BIOROUTER_REPLY_BUDGET_SECONDS` in `config.yaml` | $ | raising or 0 needs approval |
| `approvals.reply_budget_tokens` | **Reply token budget**. Tokens one reply may bill before it is asked to wrap up. 0 is unlimited. Settings > Advanced > Tool permissions. | 0 to 1000000000, tokens, 0 means unlimited | `0` | `BIOROUTER_REPLY_BUDGET_TOKENS` in `config.yaml` | $ | raising or 0 needs approval |
| `approvals.reply_budget_usd` | **Reply dollar budget**. Dollars one reply may spend before it is asked to wrap up. 0 is unlimited. Settings > Advanced > Tool permissions. | 0 to 100000, dollars, 0 means unlimited | `0` | `BIOROUTER_REPLY_BUDGET_USD` in `config.yaml` | $ | raising or 0 needs approval |
| `approvals.max_active_agents` | **Max active chats**. How many chats the server keeps running in memory at once. | 1 to 10000, chats | `100` | `BIOROUTER_MAX_ACTIVE_AGENTS` in `config.yaml` | $ | raising needs approval |

## Safety

Area `safety`: guardrails, stop rules.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `safety.tool_output_guardrail` | **Tool output guardrail** (Guardrails). What Biorouter does with secrets and personal data it finds in tool output. | `mask`, `annotate`, `off` | `annotate` | `BIOROUTER_TOOL_OUTPUT_GUARDRAIL` in `config.yaml` | X | toward `off` needs approval |
| `safety.command_policy` | **Command policy** (Guardrails). Refuse shell commands the security policy names as dangerous. | `on`, `off` | `on` | `SECURITY_COMMAND_POLICY` in `config.yaml` | X | toward `off` needs approval |
| `safety.smart_grading` | **Smart approval risk grading** (Smart approval). Smart mode grades each tool call's risk and asks only above the threshold. | `true`, `false` | on | `SMART_APPROVE_RISK_GRADING` in `config.yaml` | P | on needs approval |
| `safety.smart_threshold` | **Smart approval threshold** (Smart approval). The risk at or above which Smart mode asks. | `low`, `medium`, `high` | `medium` | `SMART_APPROVE_RISK_THRESHOLD` in `config.yaml` | P | toward `high` needs approval |
| `safety.smart_confirm_unknown` | **Ask about unknown tools** (Smart approval). Smart mode asks before a tool it has no risk grade for. | `true`, `false` | on | `SMART_APPROVE_CONFIRM_UNKNOWN` in `config.yaml` | P | off needs approval |
| `safety.smart_judge` | **Model judges unknown tools** (Smart approval). Smart mode asks a model for a verdict on an unknown tool instead of asking you. | `true`, `false` | off | `SMART_APPROVE_JUDGE` in `config.yaml` | P | on needs approval |
| `safety.scoped_grants` | **Remembered scoped grants** (Smart approval). Honour the folder and command grants you saved with Always allow here. | `true`, `false` | on | `PERMISSION_SCOPED_GRANTS` in `config.yaml` | P | on needs approval |
| `safety.search_paths` | **Extra command search paths** (Guardrails). Folders added to where tools look for programs. | a list of paths | empty | `BIOROUTER_SEARCH_PATHS` in `config.yaml` | X | any change needs approval |
| `safety.done_gate` | **Done gate** (Done gate). Before a reply ends, run the done gate checks and keep working while they fail. | `true`, `false` | off | `BIOROUTER_DONE_GATE` in `config.yaml` | X | on needs approval |
| `safety.done_gate_checks` | **Done gate checks** (Done gate). The checks the done gate runs: a command that must succeed or print some text, or a file that must exist, hold something or match a JSON schema. | a list of checks, each `shell` or `output_contains` (a command), or `file_exists`, `file_non_empty` or `json_schema` (a path) | empty | `BIOROUTER_DONE_GATE_CHECKS` in `config.yaml` | X | any change needs approval |
| `safety.done_gate_max_iterations` | **Done gate attempts** (Done gate). How many times the done gate sends work back before it lets a reply end. | 1 to 50, attempts | `3` | `BIOROUTER_DONE_GATE_MAX_ITERATIONS` in `config.yaml` | $ | raising needs approval |
| `safety.done_gate_timeout` | **Done gate check timeout** (Done gate). Seconds one check command may run. | 1 to 86400, seconds | `300` | `BIOROUTER_DONE_GATE_TIMEOUT_SECS` in `config.yaml` | $ | raising needs approval |
| `safety.loop_detection` | **Loop detection** (Stop rules: repeated calls). Warn and then stop a chat that keeps repeating nearly the same tool call. | `true`, `false` | on | `BIOROUTER_LOOP_SEMANTIC_DETECTION` in `config.yaml` | $ | off needs approval |
| `safety.loop_similarity` | **Loop similarity** (Stop rules: repeated calls). How alike two calls must be to count as a repeat (0 to 1). | 0 to 1, similarity | `0.9` | `BIOROUTER_LOOP_ARG_SIMILARITY` in `config.yaml` | $ | raising needs approval |
| `safety.loop_near_duplicate_warn` | **Repeated call warning** (Stop rules: repeated calls). The repeat that earns a warning. 0 turns the warning off. | 0 to 1000, calls, 0 means off | `4` | `BIOROUTER_LOOP_NEAR_DUP_SOFT_WARN` in `config.yaml` | V | direct |
| `safety.loop_near_duplicate_stop` | **Repeated call stop** (Stop rules: repeated calls). The repeat that is refused. 0 turns the stop off. | 0 to 1000, calls, 0 means off | `8` | `BIOROUTER_LOOP_NEAR_DUP_HARD_STOP` in `config.yaml` | $ | raising or 0 needs approval |
| `safety.loop_oscillation_warn` | **Back and forth warning** (Stop rules: repeated calls). The alternating call (A, B, A, B) that earns a warning. 0 turns it off. | 0 to 1000, calls, 0 means off | `4` | `BIOROUTER_LOOP_OSCILLATION_SOFT_WARN` in `config.yaml` | V | direct |
| `safety.loop_oscillation_stop` | **Back and forth stop** (Stop rules: repeated calls). The alternating call that is refused. 0 turns the stop off. | 0 to 1000, calls, 0 means off | `8` | `BIOROUTER_LOOP_OSCILLATION_HARD_STOP` in `config.yaml` | $ | raising or 0 needs approval |
| `safety.repetition_warn` | **Identical call warning** (Stop rules: repeated calls). The identical call that earns a warning. 0 turns it off. | 0 to 1000, calls, 0 means off | `3` | `BIOROUTER_REPETITION_SOFT_WARN` in `config.yaml` | V | direct |
| `safety.repetition_stop` | **Identical call stop** (Stop rules: repeated calls). The identical call that is refused. 0 turns the stop off. | 0 to 1000, calls, 0 means off | `5` | `BIOROUTER_REPETITION_HARD_STOP` in `config.yaml` | $ | raising or 0 needs approval |
| `safety.stall_check` | **Stall check** (Stop rules: stalls, failures and mistakes). Check now and then whether a long run is still making progress. | `true`, `false` | on | `BIOROUTER_STALL_CHECK` in `config.yaml` | $ | off needs approval |
| `safety.stall_check_after` | **Stall check start** (Stop rules: stalls, failures and mistakes). Actions before the first stall check. | 1 to 10000, actions | `30` | `BIOROUTER_STALL_CHECK_AFTER` in `config.yaml` | $ | raising needs approval |
| `safety.stall_check_every` | **Stall check interval** (Stop rules: stalls, failures and mistakes). Actions between stall checks. | 1 to 10000, actions | `10` | `BIOROUTER_STALL_CHECK_EVERY` in `config.yaml` | $ | raising needs approval |
| `safety.stall_limit` | **Stall stop** (Stop rules: stalls, failures and mistakes). Near-identical stall flags that end the turn. | 1 to 1000, flags | `2` | `BIOROUTER_STALL_LIMIT` in `config.yaml` | $ | raising needs approval |
| `safety.stall_max_flags` | **Stall flags in all** (Stop rules: stalls, failures and mistakes). Total stall flags that end the turn. | 1 to 1000, flags | `4` | `BIOROUTER_STALL_MAX_FLAGS` in `config.yaml` | $ | raising needs approval |
| `safety.failure_loop` | **Repeated failure detection** (Stop rules: stalls, failures and mistakes). Nudge and then stop a tool that fails the same way again and again. | `true`, `false` | on | `BIOROUTER_FAILURE_LOOP_DETECTION` in `config.yaml` | $ | off needs approval |
| `safety.failure_similarity` | **Failure similarity** (Stop rules: stalls, failures and mistakes). How alike two errors must be to count as the same failure (0 to 1). | 0 to 1, similarity | `0.85` | `BIOROUTER_FAILURE_ERROR_SIMILARITY` in `config.yaml` | $ | raising needs approval |
| `safety.failure_warn` | **Repeated failure nudge** (Stop rules: stalls, failures and mistakes). The repeated failure that earns a nudge. 0 turns it off. | 0 to 1000, calls, 0 means off | `3` | `BIOROUTER_FAILURE_LOOP_SOFT_WARN` in `config.yaml` | V | direct |
| `safety.failure_escalate` | **Repeated failure warning** (Stop rules: stalls, failures and mistakes). The repeated failure that earns a firm warning. 0 turns it off. | 0 to 1000, calls, 0 means off | `5` | `BIOROUTER_FAILURE_LOOP_ESCALATE` in `config.yaml` | V | direct |
| `safety.failure_stop` | **Repeated failure stop** (Stop rules: stalls, failures and mistakes). The repeated failure after which the tool is refused. 0 turns the stop off. | 0 to 1000, calls, 0 means off | `6` | `BIOROUTER_FAILURE_LOOP_HARD_STOP` in `config.yaml` | $ | raising or 0 needs approval |
| `safety.failure_retryable_stop` | **Stop retryable failures too** (Stop rules: stalls, failures and mistakes). Also stop a failure the tool calls retryable once it keeps repeating. | `true`, `false` | on | `BIOROUTER_FAILURE_LOOP_DENY_RETRYABLE` in `config.yaml` | $ | off needs approval |
| `safety.mistake_streak` | **Mistake streak detection** (Stop rules: stalls, failures and mistakes). Nudge a chat that makes the same kind of mistake several times in a row. | `true`, `false` | on | `BIOROUTER_MISTAKE_STREAK_DETECTION` in `config.yaml` | $ | off needs approval |
| `safety.mistake_nudge` | **Mistake streak nudge** (Stop rules: stalls, failures and mistakes). The mistake that earns a nudge. 0 turns it off. | 0 to 1000, calls, 0 means off | `3` | `BIOROUTER_MISTAKE_STREAK_NUDGE` in `config.yaml` | V | direct |
| `safety.mistake_escalate` | **Mistake streak warning** (Stop rules: stalls, failures and mistakes). The mistake that earns a firm warning. 0 turns it off. | 0 to 1000, calls, 0 means off | `6` | `BIOROUTER_MISTAKE_STREAK_ESCALATE` in `config.yaml` | V | direct |
| `safety.provider_error_retries` | **Provider error retries** (Stop rules: stalls, failures and mistakes). How many times a reply is retried after the model's provider fails. | 0 to 20, retries | `1` | `BIOROUTER_PROVIDER_ERROR_RETRIES` in `config.yaml` | $ | raising needs approval |
| `safety.shell_sandbox` | **Shell sandbox** (Sandbox, checkpoints and hooks). Run shell commands inside the operating system's sandbox. | `strict`, `auto`, `off` | `off` | `BIOROUTER_SHELL_SANDBOX` in `config.yaml` | X | toward `off` needs approval |
| `safety.shell_sandbox_backend` | **Shell sandbox backend** (Sandbox, checkpoints and hooks). Which sandbox runs shell commands on Linux. | `auto`, `landlock`, `bubblewrap` | `auto` | `BIOROUTER_SHELL_SANDBOX_BACKEND` in `config.yaml` | X | any change needs approval |
| `safety.shell_sandbox_network` | **Shell sandbox network** (Sandbox, checkpoints and hooks). Whether sandboxed shell commands may reach the network. | `true`, `false` | off | `BIOROUTER_SHELL_SANDBOX_NETWORK` in `config.yaml` | X | on needs approval |
| `safety.checkpoints` | **Checkpoints** (Sandbox, checkpoints and hooks). Save a restorable copy of files before tools change them. | `true`, `false` | off | `BIOROUTER_CHECKPOINTS` in `config.yaml` | X | off needs approval |
| `safety.project_hooks` | **Project hooks** (Sandbox, checkpoints and hooks). Run hooks a project's folder declares. | `true`, `false` | off | `BIOROUTER_ALLOW_PROJECT_HOOKS` in `config.yaml` | X | on needs approval |
| `safety.ca_certificate` | **CA certificate** (Certificates). A certificate file for the connections to model providers; you choose the file. Settings > Advanced > Configuration. |  |  | `BIOROUTER_CA_CERT_PATH` in `config.yaml` | X | only the person |
| `safety.client_certificate` | **Client certificate** (Certificates). A certificate file for the connections to model providers; you choose the file. Settings > Advanced > Configuration. |  |  | `BIOROUTER_CLIENT_CERT_PATH` in `config.yaml` | X | only the person |
| `safety.client_certificate_private` | **Client certificate private file** (Certificates). A certificate file for the connections to model providers; you choose the file. Settings > Advanced > Configuration. |  |  | `BIOROUTER_CLIENT_KEY_PATH` in `config.yaml` | X | only the person |

## Capabilities

Area `capabilities`: what new chats start with.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `capabilities.developer` | **Developer**. Whether new chats start with Developer. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.developer.enabled` in `config.yaml` | P | direct |
| `capabilities.computercontroller` | **Biorouter Copilot**. Whether new chats start with Biorouter Copilot. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.computercontroller.enabled` in `config.yaml` | P | direct |
| `capabilities.browser` | **Biorouter Browser**. Whether new chats start with Biorouter Browser. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.browser.enabled` in `config.yaml` | P | direct |
| `capabilities.webdocuments` | **Web & Documents**. Whether new chats start with Web & Documents. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.webdocuments.enabled` in `config.yaml` | V | direct |
| `capabilities.a2ui` | **A2UI**. Whether new chats start with A2UI. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.a2ui.enabled` in `config.yaml` | V | direct |
| `capabilities.code_execution` | **Code Execution**. Whether new chats start with Code Execution. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.code_execution.enabled` in `config.yaml` | P | direct |
| `capabilities.extensionmanager` | **Extension Manager**. Whether new chats start with Extension Manager. Open chats keep their own tools. Extensions > New chats. | `true`, `false` | on | `extensions.extensionmanager.enabled` in `config.yaml` | P | direct |
| `capabilities.skills` | **Skills**. Whether new chats start with Skills. Open chats keep their own tools. Skills > New chats. | `true`, `false` | on | `extensions.skills.enabled` in `config.yaml` | V | direct |
| `capabilities.todo` | **Todo**. Whether new chats start with Todo. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.todo.enabled` in `config.yaml` | V | direct |
| `capabilities.memory` | **Memory**. Whether new chats start with Memory. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.memory.enabled` in `config.yaml` | V | direct |
| `capabilities.knowledge` | **Knowledge**. Whether new chats start with Knowledge. Open chats keep their own tools. Knowledge > New chats. | `true`, `false` | on | `extensions.knowledge.enabled` in `config.yaml` | V | direct |
| `capabilities.agent_drafter` | **Application Drafter**. Whether new chats start with Application Drafter. Open chats keep their own tools. Applications > New chats. | `true`, `false` | on | `extensions.agent_drafter.enabled` in `config.yaml` | P | direct |
| `capabilities.chatrecall` | **Chat Recall**. Whether new chats start with Chat Recall. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.chatrecall.enabled` in `config.yaml` | X | direct |
| `capabilities.workspace` | **Workspace Control**. Whether new chats start with Workspace Control. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.workspace.enabled` in `config.yaml` | P | direct |
| `capabilities.crew` | **Crew**. Whether new chats start with Crew. Open chats keep their own tools. Crew > New chats. | `true`, `false` | on | `extensions.crew.enabled` in `config.yaml` | P | direct |
| `capabilities.decisions` | **Decisions**. Whether new chats start with Decisions. Open chats keep their own tools. Models > Decision models. | `true`, `false` | on | `extensions.decisions.enabled` in `config.yaml` | $ | direct |
| `capabilities.models` | **Model setup**. Whether new chats start with Model setup. Open chats keep their own tools. Models > In use. | `true`, `false` | on | `extensions.models.enabled` in `config.yaml` | V | direct |
| `capabilities.settings` | **Settings**. Whether new chats start with Settings, which reads and changes these settings when you ask. Open chats keep their own tools. Settings > Advanced > New chats start with. | `true`, `false` | on | `extensions.settings.enabled` in `config.yaml` | V | direct |
| `capabilities.dictionary` | **Dictionary**. Whether new chats start with the Dictionary, which suggests words from your messages. Models > Speech models > Dictionary. | `true`, `false` | on | `extensions.dictionary.enabled` in `config.yaml` | P | on needs approval |

## Contexts

Area `contexts`: contexts, auto-compaction.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `contexts.office_word` | **Word documents**. Offer the Word documents context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_office_word` in `config.yaml` | V | direct |
| `contexts.office_powerpoint` | **PowerPoint**. Offer the PowerPoint context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_office_powerpoint` in `config.yaml` | V | direct |
| `contexts.office_excel` | **Excel spreadsheets**. Offer the Excel spreadsheets context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_office_excel` in `config.yaml` | V | direct |
| `contexts.office_pdf` | **PDF documents**. Offer the PDF documents context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_office_pdf` in `config.yaml` | V | direct |
| `contexts.about_biorouter` | **Biorouter overview**. Offer the Biorouter overview context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_about_biorouter` in `config.yaml` | V | direct |
| `contexts.develop_biorouter` | **Develop Biorouter**. Offer the Develop Biorouter context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_develop_biorouter` in `config.yaml` | V | direct |
| `contexts.develop_biorouter_extension` | **Develop Biorouter extension**. Offer the Develop Biorouter extension context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_develop_biorouter_extension` in `config.yaml` | V | direct |
| `contexts.develop_biorouter_skill` | **Develop Biorouter skill**. Offer the Develop Biorouter skill context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_develop_biorouter_skill` in `config.yaml` | V | direct |
| `contexts.multiplex` | **Multiplex**. Use Multiplex for large tasks in every chat. When off, it starts only when asked for, or with /multiplex. Settings > Advanced > Contexts. | `true`, `false` | off | `context_multiplex` in `config.yaml` | V | direct |
| `contexts.knowledge_bases` | **Knowledge**. Offer the Knowledge context to chats. Settings > Advanced > Contexts. | `true`, `false` | on | `context_knowledge_bases` in `config.yaml` | V | direct |
| `contexts.auto_compaction` | **Default auto-compaction for all chats**. Summarise a chat when its context is this full: the default for every chat. 0 turns it off; a chat can set its own. Settings > Advanced > Contexts. | 0 to 99, 0 means off | `80` | `BIOROUTER_AUTO_COMPACT_THRESHOLD` in `config.yaml` | V | direct |

## App SDK

Area `app_sdk`: application guardrails.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `app_sdk.pii_guardrail` | **PII / PHI guardrail**. Mask personal and health information typed into an application. Settings > Advanced > App SDK. | `true`, `false` | off | `brsdk_pii_guardrail` in `config.yaml` | X | off needs approval |
| `app_sdk.encrypted_vault` | **Encrypted vault**. Encrypt what applications store. Settings > Advanced > App SDK. | `true`, `false` | off | `brsdk_encryption` in `config.yaml` | X | off needs approval |
| `app_sdk.goal_guardrail` | **Goal stop-hook guardrail**. Check an application's agent against its goal before it stops. Settings > Advanced > App SDK. | `true`, `false` | off | `brsdk_llm_guardrails` in `config.yaml` | V | direct |
| `app_sdk.tracing` | **Agent tracing**. Keep a timeline of what an application's agent did. Settings > Advanced > App SDK. | `true`, `false` | off | `brsdk_tracing` in `config.yaml` | V | direct |
| `app_sdk.output_retries` | **Structured output retries**. How many times an application's agent retries output that does not fit its schema. | 0 to 10, retries | `2` | `brsdk_output_retries` in `config.yaml` | $ | raising needs approval |

## Dictation

Area `dictation`: speech input.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `dictation.language` | **Dictation language**. The language dictation listens for, as a language code. Models > Speech models. | text, for example `en` | `en` | `BIOROUTER_DICTATION_LANGUAGE` in `config.yaml` | V | direct |
| `dictation.microphone` | **Microphone**. Which microphone dictation records from, by the browser's device id; System default when unset. Models > Speech models. | text, for example `default` | `default` | the app's `biorouter:dictation-viewer` (`deviceId`) | V | direct |
| `dictation.noise_reduction` | **Noise reduction**. Reduce background noise while recording. Models > Speech models. | `true`, `false` | off | the app's `biorouter:dictation-viewer` (`noiseReduction`) | V | direct |
| `dictation.floating_button` | **Dictation button**. Show the microphone button in the composer. Models > Speech models. | `true`, `false` | on | the app's `biorouter:dictation-viewer` (`showButton`) | V | direct |
| `dictation.anywhere` | **Dictate into other apps**. A shortcut and tray item dictate into whatever app is in front. Models > Speech models. | `true`, `false` | off | `dictation/anywhere.json` (`enabled`) | P | on needs approval |
| `dictation.shortcut` | **Dictation shortcut**. The keyboard shortcut that starts dictating into other apps. Models > Speech models. | a keyboard shortcut | none | `dictation/anywhere.json` (`shortcut`) | V | direct |
| `dictation.fn_key` | **Dictate with the fn key**. Hold fn to talk, double-tap for hands-free (macOS). Models > Speech models. | `true`, `false` | on | `dictation/fn-key.json` (`enabled`) | P | on needs approval |
| `dictation.key` | **Dictation key**. Which press dictates: Automatic, fn alone, or a modifier with fn. Models > Speech models. | `automatic`, `fn`, `modifier` | `automatic` | `dictation/fn-key.json` (`combination`) | V | direct |
| `dictation.fn_modifier` | **Key held with fn**. The modifier held with fn. Models > Speech models. | `option`, `control`, `shift` | `option` | `dictation/fn-key.json` (`modifier`) | V | direct |
| `dictation.fn_other_apps` | **Use fn in other apps**. fn also dictates into other apps, through Dictate into other apps. Models > Speech models. | `true`, `false` | off | `dictation/fn-key.json` (`otherApps`) | P | on needs approval |
| `dictation.type_into_front_app` | **Type into the front app**. Dictation into another app types the words there instead of leaving them on the clipboard (macOS). Models > Speech models. | `true`, `false` | on | `dictation/insert.json` (`enabled`) | P | on needs approval |
| `dictation.history` | **Dictation history**. Keep new dictations so you can find them later. Models > Speech models > Dictation history. | `true`, `false` | on | the dictation_history record | X | on needs approval |
| `dictation.public_by_default` | **Save new dictations as public**. A new dictation may be public when nothing about it says private. Models > Speech models > Dictation history. | `true`, `false` | off | the dictation_history record | X | on needs approval |
| `dictation.idle_unload` | **Unload speech model after**. Seconds of quiet before the speech model leaves memory. | 0 to 86400, seconds, 0 means never unloads | `300` | `BIOROUTER_DICTATION_IDLE_UNLOAD_SECS` in `config.yaml` | V | direct |

## Dictionary

Area `dictionary`: agent's terms, learning words.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `dictionary.agent_terms` | **Agent's terms**. What happens to a word an agent adds to your dictionary. Models > Speech models > Dictionary. | `suggest`, `on_request`, `add` | `on_request` | the dictionary record | P | toward `add` needs approval |
| `dictionary.learn_from_chats` | **Suggest words from my messages**. Suggest dictionary words from what you write in public chats. Models > Speech models > Dictionary. | `true`, `false` | on | the dictionary record | X | on needs approval |

## Usage and cost

Area `usage`: spending limits.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `usage.monthly_limit` | **Monthly limit**. Stop every chat once this month's spending reaches it. Settings > Usage and cost. | `{"dollars": 200}` or `{"tokens": 500000}`, or none | none | the usage record | $ | needs approval |
| `usage.chat_default_limit` | **Default limit per chat**. Stop a chat without its own limit once it has spent this much. Settings > Usage and cost. | `{"dollars": 200}` or `{"tokens": 500000}`, or none | none | the usage record | $ | needs approval |

## Privacy

Area `privacy`: privacy tiers, mixing.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `privacy.tiers` | **Privacy tiers**. Keep chats that touch a private model or source away from public models. Settings > Privacy. | `true`, `false` | on | the privacy_master_switch record | X | off needs approval and sign-in |
| `privacy.mixing` | **Cross-institution mixing**. What happens before data crosses between institutions. It has no control yet. Settings > Advanced > Configuration. | `strict`, `standard`, `open` | `standard` | the privacy_mixing record | X | toward `open` needs approval and sign-in |
| `privacy.disclosure_acknowledgement` | **Privacy disclosure acknowledgement**. Your acknowledgement of the privacy statement; only you give it. Settings > Privacy. |  |  |  | X | only the person |
| `privacy.declassify_chat` | **Declassify a chat**. Return a private chat to public; only you can. |  |  |  | X | only the person |

## This chat

Area `this_chat`: effort, compaction, limit.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `this_chat.effort` | **Effort**. How hard this chat's model thinks. Deep raises the output budget and the cost. | `quick`, `normal`, `deep` | `normal` | the app's `biorouter.reasoningEffort.v2:session:{session}` | V | direct |
| `this_chat.auto_compaction` | **This chat's auto-compaction**. Summarise this chat when its context is this full. 0 turns it off. | 0 to 99, 0 means off | `80` | the chat | V | direct |
| `this_chat.usage_limit` | **This chat's usage limit**. Stop this chat once it has spent this much. | `{"dollars": 200}` or `{"tokens": 500000}`, `"unlimited"`, or none | none | the chat | $ | needs approval |

## Terminal

Area `terminal`: classic CLI.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `terminal.theme` | **Terminal theme**. The classic CLI's colours. | `light`, `dark`, `ansi` | `ansi` | `BIOROUTER_CLI_THEME` in `config.yaml` | C | direct |
| `terminal.tool_output` | **Hide tool output below**. The way to see less tool output in the classic CLI: it hides output ranked below this floor. 0 shows all, 0.2 hides the least important, 0.8 shows only the most important. | 0 to 1, priority, higher hides more | `0` | `BIOROUTER_CLI_MIN_PRIORITY` in `config.yaml` | C | direct |
| `terminal.show_cost` | **Cost line**. Print what each reply cost in the classic CLI. | `true`, `false` | off | `BIOROUTER_CLI_SHOW_COST` in `config.yaml` | C | direct |
| `terminal.edit_mode` | **Edit mode**. The classic CLI's line editing keys. | `emacs`, `vi` | `emacs` | `EDIT_MODE` in `config.yaml` | C | direct |
| `terminal.newline_key` | **Newline key**. The letter that, with Control, adds a new line in the terminal. | text, for example `j` | `j` | `BIOROUTER_CLI_NEWLINE_KEY` in `config.yaml` | C | direct |
| `terminal.thinking_messages` | **Waiting messages**. Show playful messages while the classic CLI waits for a reply. | `true`, `false` | on | `RANDOM_THINKING_MESSAGES` in `config.yaml` | C | direct |
| `terminal.debug` | **Debug output**. Print full tool output and details in the classic CLI. | `true`, `false` | off | `BIOROUTER_DEBUG` in `config.yaml` | C | direct |
| `terminal.system_prompt_file` | **System prompt file**. A file whose text the classic CLI puts in front of Biorouter's instructions; you choose it. |  |  | `BIOROUTER_SYSTEM_PROMPT_FILE_PATH` in `config.yaml` | X | only the person |
| `terminal.system_prompt_mode` | **System prompt file mode**. Whether the prompt file comes before Biorouter's instructions or replaces them. | `compose`, `replace` | `compose` | `BIOROUTER_SYSTEM_PROMPT_OVERRIDE_MODE` in `config.yaml` | X | toward `replace` needs approval |
| `terminal.show_thinking` | **Show thinking**. Show the model's thinking in the classic CLI. Read from the terminal's environment when it starts. |  |  | `BIOROUTER_CLI_SHOW_THINKING` in the environment | C | refused: Read only from the environment the terminal starts with. Set `BIOROUTER_CLI_SHOW_THINKING` there. |
| `terminal.dictation_key` | **Terminal dictation key**. Read from the terminal's environment when it starts. |  |  | `BIOROUTER_CLI_DICTATION_KEY` in the environment | C | refused: Read only from the environment the terminal starts with. Set `BIOROUTER_CLI_DICTATION_KEY` there. |
| `terminal.dictation_device` | **Terminal microphone**. Read from the terminal's environment when it starts. |  |  | `BIOROUTER_CLI_DICTATION_DEVICE` in the environment | C | refused: Read only from the environment the terminal starts with. Set `BIOROUTER_CLI_DICTATION_DEVICE` there. |
| `terminal.classic` | **Classic CLI**. Read from the terminal's environment when it starts. |  |  | `BIOROUTER_CLI_CLASSIC` in the environment | C | refused: Read only from the environment the terminal starts with. Set `BIOROUTER_CLI_CLASSIC` there. |

## Advanced

Area `advanced`: agent loop tunables.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `advanced.status_check_interval` | **Status check interval** (Loop pacing). Least seconds between two checks on the same running job. | 0 to 3600, seconds | `30` | `BIOROUTER_STATUS_CHECK_MIN_INTERVAL_SECONDS` in `config.yaml` | V | direct |
| `advanced.monitor_stop_settle` | **Monitor stop settle time** (Loop pacing). Seconds a stopped monitor waits for work to settle. | 0 to 3600, seconds | `30` | `BIOROUTER_MONITOR_STOP_SETTLE_SECS` in `config.yaml` | V | direct |
| `advanced.normalize_each_turn` | **Repair the conversation each turn** (Loop pacing). Fix malformed message pairs before each request. | `true`, `false` | on | `BIOROUTER_NORMALIZE_EACH_TURN` in `config.yaml` | V | direct |
| `advanced.incremental_normalize` | **Incremental repair** (Loop pacing). Repair only the new part of a conversation. | `true`, `false` | on | `BIOROUTER_INCREMENTAL_NORMALIZE` in `config.yaml` | V | direct |
| `advanced.tool_error_taxonomy` | **Classify tool errors** (Loop pacing). Sort tool errors into kinds the model can act on. | `true`, `false` | on | `BIOROUTER_TOOL_ERROR_TAXONOMY` in `config.yaml` | V | direct |
| `advanced.tool_error_annotation` | **Annotate tool errors** (Loop pacing). Add a short hint to a classified tool error. | `true`, `false` | on | `BIOROUTER_TOOL_ERROR_ANNOTATION` in `config.yaml` | V | direct |
| `advanced.post_edit_diagnostics` | **Diagnostics after edits** (Loop pacing). Run a language checker after a file edit and show the model what it finds. | `true`, `false` | off | `BIOROUTER_POST_EDIT_DIAGNOSTICS` in `config.yaml` | V | direct |
| `advanced.post_edit_reflections` | **Diagnostics rounds** (Loop pacing). How many times diagnostics send an edit back. | 0 to 20, rounds | `3` | `BIOROUTER_POST_EDIT_DIAGNOSTICS_MAX_REFLECTIONS` in `config.yaml` | $ | raising needs approval |
| `advanced.subagent_background` | **Subagents run in the background** (Loop pacing). Let a chat keep working while its subagents run. | `true`, `false` | off | `BIOROUTER_SUBAGENT_BACKGROUND` in `config.yaml` | V | direct |
| `advanced.subagent_max_pending` | **Subagents waiting** (Loop pacing). How many subagents may wait to start. | 1 to 1000, subagents | `56` | `BIOROUTER_SUBAGENT_MAX_PENDING` in `config.yaml` | $ | raising needs approval |
| `advanced.decision_max_concurrent` | **Decision calls at once** (Loop pacing). How many decision model calls run at once. 0 uses the provider's own limit. | 0 to 256, calls, 0 means the provider's own limit | `0` | `BIOROUTER_DECISION_MAX_CONCURRENT` in `config.yaml` | $ | raising needs approval |
| `advanced.decision_timeout` | **Decision call timeout** (Loop pacing). Seconds a decision model call may take. 0 uses the provider's own limit. | 0 to 3600, seconds, 0 means the provider's own limit | `0` | `BIOROUTER_DECISION_TIMEOUT` in `config.yaml` | $ | raising needs approval |
| `advanced.self_critique` | **Self-critique** (Loop pacing). Ask the model to review its reply before it ends. Each pass is another model call. | `true`, `false` | off | `BIOROUTER_SELF_CRITIQUE` in `config.yaml` | V | direct |
| `advanced.self_critique_passes` | **Self-critique passes** (Loop pacing). How many review passes self-critique makes. | 1 to 10, passes | `1` | `BIOROUTER_SELF_CRITIQUE_MAX_PASSES` in `config.yaml` | $ | raising needs approval |
| `advanced.workflow_retry_timeout` | **Workflow retry timeout** (Loop pacing). Seconds a workflow's retry check may run. | 1 to 86400, seconds | `300` | `BIOROUTER_WORKFLOW_RETRY_TIMEOUT_SECONDS` in `config.yaml` | $ | raising needs approval |
| `advanced.workflow_failure_timeout` | **Workflow failure step timeout** (Loop pacing). Seconds a workflow's on-failure step may run. | 1 to 86400, seconds | `600` | `BIOROUTER_WORKFLOW_ON_FAILURE_TIMEOUT_SECONDS` in `config.yaml` | $ | raising needs approval |
| `advanced.coding_agent_turn_timeout` | **Coding agent turn timeout** (Loop pacing). Seconds one Claude Code or Codex turn may run. 0 is unlimited. | 0 to 86400, seconds, 0 means unlimited | `0` | `BIOROUTER_CODING_AGENT_TURN_TIMEOUT_SECS` in `config.yaml` | $ | raising or 0 needs approval |
| `advanced.coding_agent_tool_timeout` | **Coding agent tool timeout** (Loop pacing). Seconds a tool call from Claude Code or Codex may run. | 0 to 86400, seconds, 0 means the default | `1860` | `BIOROUTER_CODING_AGENT_TOOL_TIMEOUT_SECS` in `config.yaml` | $ | raising needs approval |
| `advanced.auto_compact_max_tokens` | **Compaction token ceiling** (Context and compaction). Compact by this many tokens even when the chat is not yet full. 0 has no ceiling. | 0 to 10000000, tokens, 0 means no ceiling | `0` | `BIOROUTER_AUTO_COMPACT_MAX_TOKENS` in `config.yaml` | V | direct |
| `advanced.eager_compaction` | **Compact ahead of time** (Context and compaction). Prepare a compaction in the background before it is needed. | `true`, `false` | on | `BIOROUTER_EAGER_COMPACT` in `config.yaml` | V | direct |
| `advanced.compact_keep_turns` | **Turns kept after compaction** (Context and compaction). Recent turns kept word for word when a chat is compacted. | 0 to 100, turns | `4` | `BIOROUTER_COMPACT_KEEP_LAST_TURNS` in `config.yaml` | V | direct |
| `advanced.compact_fast_model` | **Compact with a fast model** (Context and compaction). Summarise with the provider's faster model. | `true`, `false` | off | `BIOROUTER_COMPACT_USE_FAST_MODEL` in `config.yaml` | V | direct |
| `advanced.compact_fast_estimate` | **Fast size estimate** (Context and compaction). Estimate a chat's size from its bytes instead of counting tokens. | `true`, `false` | on | `BIOROUTER_COMPACT_FAST_ESTIMATE` in `config.yaml` | V | direct |
| `advanced.compact_bytes_per_token` | **Bytes per token estimate** (Context and compaction). The bytes counted as one token in the fast estimate. | 0.5 to 16, bytes | `3` | `BIOROUTER_COMPACT_ESTIMATE_BYTES_PER_TOKEN` in `config.yaml` | V | direct |
| `advanced.max_pinned_messages` | **Pinned messages kept** (Context and compaction). How many pinned messages survive compaction. | 0 to 1000, messages | `32` | `BIOROUTER_MAX_PINNED_MESSAGES` in `config.yaml` | V | direct |
| `advanced.max_pinned_share` | **Pinned share of context** (Context and compaction). The most of a chat's context pinned messages may take. | 0 to 100 | `25` | `BIOROUTER_MAX_PINNED_CONTEXT_SHARE` in `config.yaml` | V | direct |
| `advanced.tool_result_elision` | **Trim old tool results** (Context and compaction). Replace old, large tool results with a short note when context runs low. | `true`, `false` | on | `BIOROUTER_TOOL_RESULT_ELISION` in `config.yaml` | V | direct |
| `advanced.elision_min_chars` | **Smallest result trimmed** (Context and compaction). Characters below which a tool result is never trimmed. | 0 to 10000000, characters | `1500` | `BIOROUTER_TOOL_RESULT_ELISION_MIN_CHARS` in `config.yaml` | V | direct |
| `advanced.elision_min_prunable` | **Least worth trimming** (Context and compaction). Tokens there must be to trim before any trimming happens. | 0 to 10000000, tokens | `25000` | `BIOROUTER_TOOL_RESULT_ELISION_MIN_PRUNABLE_TOKENS` in `config.yaml` | V | direct |
| `advanced.elision_protect` | **Recent results kept** (Context and compaction). Tokens of the most recent tool results never trimmed. | 0 to 10000000, tokens | `40000` | `BIOROUTER_TOOL_RESULT_ELISION_PROTECT_TOKENS` in `config.yaml` | V | direct |
| `advanced.large_response_tokens` | **Large tool result size** (Context and compaction). Tokens above which a tool result is saved to a file and previewed. | 100 to 10000000, tokens | `10000` | `BIOROUTER_LARGE_RESPONSE_TOKENS` in `config.yaml` | V | direct |
| `advanced.large_response_preview` | **Large result preview** (Context and compaction). Tokens of a large result shown in the chat. | 0 to 1000000, tokens | `2000` | `BIOROUTER_LARGE_RESPONSE_PREVIEW_TOKENS` in `config.yaml` | V | direct |
| `advanced.context_file_names` | **Project instruction files** (Context and compaction). File names in a chat's folder whose text joins Biorouter's instructions every turn. | a list of file names | `.biorouterhints`, `AGENTS.md` | `CONTEXT_FILE_NAMES` in `config.yaml` | X | any change needs approval |
| `advanced.moim_anchored` | **Keep context notes in place** (Context and compaction). Leave each context note where it was first written, which keeps the provider's cache warm. | `true`, `false` | on | `BIOROUTER_MOIM_ANCHORED` in `config.yaml` | V | direct |
| `advanced.session_blob_lazy_load` | **Load large messages on demand** (Context and compaction). Leave large stored messages on disk until a chat needs them. | `true`, `false` | off | `BIOROUTER_SESSION_BLOB_LAZY_LOAD` in `config.yaml` | V | direct |
| `advanced.session_blob_threshold` | **Large message size** (Context and compaction). Bytes above which a message is stored on its own. | 1024 to 1073741824, bytes | `65536` | `BIOROUTER_SESSION_BLOB_THRESHOLD_BYTES` in `config.yaml` | V | direct |
| `advanced.injection_budget` | **Instruction budget** (Context budgets and file map). Tokens that extension instructions and project instruction files may take together each turn. 0 has no ceiling. | 0 to 1000000, tokens, 0 means no ceiling | `48000` | `CONTEXT_INJECTION_BUDGET_TOKENS` in `config.yaml` | V | direct |
| `advanced.hints_file_budget` | **Instruction file size** (Context budgets and file map). Tokens one project instruction file may take before it is cut. 0 has no ceiling. | 0 to 1000000, tokens, 0 means no ceiling | `24000` | `MAX_HINTS_FILE_TOKENS` in `config.yaml` | V | direct |
| `advanced.context_note_budget` | **Context note size** (Context budgets and file map). Tokens one context note may take before it is cut. 0 has no ceiling. | 0 to 1000000, tokens, 0 means no ceiling | `8000` | `MAX_MOIM_TOKENS` in `config.yaml` | V | direct |
| `advanced.skill_body_budget` | **Skill text size** (Context budgets and file map). Tokens a skill you choose may add to a turn before it is cut. 0 has no ceiling. | 0 to 1000000, tokens, 0 means no ceiling | `16000` | `MAX_SKILL_BODY_TOKENS` in `config.yaml` | V | direct |
| `advanced.workspace_map` | **Workspace file map** (Context budgets and file map). Give the model a short map of the files in the chat's folder each turn. | `true`, `false` | on | `CONTEXT_WORKSPACE_SUMMARY` in `config.yaml` | V | direct |
| `advanced.workspace_map_entries` | **File map entries** (Context budgets and file map). Most files the workspace file map lists. | 1 to 20000, files | `200` | `CONTEXT_WORKSPACE_SUMMARY_MAX_ENTRIES` in `config.yaml` | V | direct |
| `advanced.workspace_map_depth` | **File map depth** (Context budgets and file map). Folder levels the workspace file map walks. | 1 to 32, levels | `3` | `CONTEXT_WORKSPACE_SUMMARY_MAX_DEPTH` in `config.yaml` | V | direct |
| `advanced.workspace_map_tokens` | **File map size** (Context budgets and file map). Tokens the workspace file map may take. 0 has no ceiling. | 0 to 100000, tokens, 0 means no ceiling | `2000` | `CONTEXT_WORKSPACE_SUMMARY_MAX_TOKENS` in `config.yaml` | V | direct |
| `advanced.workspace_map_refresh` | **File map refresh** (Context budgets and file map). Seconds a workspace file map is reused before the folder is walked again. | 0 to 86400, seconds | `30` | `CONTEXT_WORKSPACE_SUMMARY_TTL_SECS` in `config.yaml` | V | direct |
| `advanced.workspace_map_wait` | **File map wait** (Context budgets and file map). Milliseconds a turn waits for the folder walk before going on without a map. 0 means the default. | 0 to 60000, milliseconds, 0 means the default | `1500` | `CONTEXT_WORKSPACE_SUMMARY_BUDGET_MS` in `config.yaml` | V | direct |
| `advanced.llamacpp_context_size` | **Llama Server context window** (Local runtime). Tokens of context the local Llama Server allocates. 0 picks one for this computer. | 0 to 262144, tokens, 0 means automatic | `0` | `LLAMACPP_CONTEXT_SIZE` in `config.yaml` | V | direct |
| `advanced.llamacpp_thinking` | **Llama Server thinking** (Local runtime). Let local models think before answering at Normal effort. | `true`, `false` | off | `LLAMACPP_ENABLE_THINKING` in `config.yaml` | V | direct |
| `advanced.llamacpp_parallel` | **Llama Server requests at once** (Local runtime). How many requests the local Llama Server serves at once. | 1 to 16, requests | `1` | `LLAMACPP_PARALLEL` in `config.yaml` | V | direct |
| `advanced.llamacpp_port` | **Llama Server port** (Local runtime). The local port the managed Llama Server listens on. | 1024 to 65535, port | `11543` | `LLAMACPP_PORT` in `config.yaml` | V | direct |
| `advanced.llamacpp_spec_type` | **Llama Server speculative decoding** (Local runtime). The speculative decoding the local Llama Server uses; none turns it off. | text, for example `none` | `ngram-simple` | `LLAMACPP_SPEC_TYPE` in `config.yaml` | V | direct |
| `advanced.llamacpp_startup_timeout` | **Llama Server start timeout** (Local runtime). Seconds the local Llama Server may take to start. | 1 to 86400, seconds | `300` | `LLAMACPP_STARTUP_TIMEOUT` in `config.yaml` | $ | raising needs approval |
| `advanced.llamacpp_timeout` | **Llama Server idle timeout** (Local runtime). Seconds a local request may go silent. 0 is the default for this computer. | 0 to 86400, seconds, 0 means the default | `0` | `LLAMACPP_TIMEOUT` in `config.yaml` | $ | raising needs approval |
| `advanced.ollama_num_ctx` | **Ollama context window** (Local runtime). Tokens of context sent to Ollama with every request. | 2048 to 262144, tokens | `65536` | `OLLAMA_NUM_CTX` in `config.yaml` | V | direct |
| `advanced.ollama_keep_alive` | **Ollama keep alive** (Local runtime). How long Ollama keeps a model loaded, as 30m, 1h, seconds, or -1 for always. | text, for example `1h` | `30m` | `OLLAMA_KEEP_ALIVE` in `config.yaml` | V | direct |
| `advanced.ollama_think` | **Ollama thinking** (Local runtime). Whether Normal effort asks Ollama models to think. | `true`, `false` | off | `OLLAMA_THINK` in `config.yaml` | V | direct |
| `advanced.ollama_timeout` | **Ollama idle timeout** (Local runtime). Seconds an Ollama request may go silent. | 1 to 86400, seconds | `600` | `OLLAMA_TIMEOUT` in `config.yaml` | $ | raising needs approval |
| `advanced.llamacpp_binary` | **Llama Server program** (Local runtime). The llama-server program Biorouter runs; you choose the file. Settings > Advanced > Configuration. |  |  | `BIOROUTER_LLAMACPP_BIN` in `config.yaml` | X | only the person |
| `advanced.loop_safety_trace` | **Loop safety trace** (Diagnostics). Log what the stop rules saw and decided. | `true`, `false` | on | `BIOROUTER_LOOP_SAFETY_TRACE` in `config.yaml` | V | direct |
| `advanced.prompt_variant` | **Prompt variant** (Diagnostics). Pin the instructions' variant instead of choosing by model. | `auto`, `default`, `small_local` | `auto` | `BIOROUTER_SYSTEM_PROMPT_VARIANT` in `config.yaml` | V | direct |
| `advanced.subagent_max_turns` | **Subagent max turns** (Subagents). Turns one subagent may take. | 1 to 1000, turns | `25` | `BIOROUTER_SUBAGENT_MAX_TURNS` in `config.yaml` | $ | raising needs approval |
| `advanced.subagent_max_concurrent` | **Subagents at once** (Subagents). Subagents that may run at once. | 1 to 256, subagents | `8` | `BIOROUTER_SUBAGENT_MAX_CONCURRENT` in `config.yaml` | $ | raising needs approval |
| `advanced.subagent_max_inflight` | **Subagents in flight** (Subagents). Subagents that may be started and unfinished. | 1 to 10000, subagents | `64` | `BIOROUTER_SUBAGENT_MAX_INFLIGHT` in `config.yaml` | $ | raising needs approval |
| `advanced.max_child_tabs` | **Subagent tabs shown** (Subagents). Subagent tabs a chat shows at once. | 1 to 64, tabs | `4` | `BIOROUTER_WORKSPACE_MAX_VISIBLE_CHILD_TABS` in `config.yaml` | V | direct |
| `advanced.max_injected_turns` | **Prompts sent at once** (Subagents). Prompts one chat may send into other chats at once. | 1 to 64, prompts | `4` | `BIOROUTER_WORKSPACE_MAX_INJECTED_TURNS` in `config.yaml` | $ | raising needs approval |
| `advanced.scheduler_pause_when_active` | **Pause schedules while you work** (Workspace and tools). Hold scheduled runs while a chat is busy. | `true`, `false` | on | `BIOROUTER_SCHEDULER_PAUSE_ON_ACTIVE` in `config.yaml` | V | direct |
| `advanced.confirmation_timeout` | **Approval card timeout** (Workspace and tools). Seconds an approval card waits. 0 waits without end. | 0 to 86400, seconds, 0 means unlimited | `3600` | `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` in `config.yaml` | $ | raising or 0 needs approval |
| `advanced.tool_max_concurrent` | **Tool calls at once** (Workspace and tools). Tool calls one reply runs at once. | 1 to 1024, calls | `8` | `BIOROUTER_TOOL_MAX_CONCURRENT` in `config.yaml` | $ | raising needs approval |
| `advanced.tool_response_streaming` | **Stream tool output live** (Workspace and tools). Show tool output as it arrives rather than when the tool finishes; turning it off hides nothing. | `true`, `false` (off hides nothing) | on | `BIOROUTER_TOOL_RESPONSE_STREAMING` in `config.yaml` | V | direct |
| `advanced.tool_write_ordering` | **Order file writes** (Workspace and tools). Run tool calls that write files one after another. | `true`, `false` | on | `BIOROUTER_TOOL_WRITE_ORDERING` in `config.yaml` | V | direct |
| `advanced.tool_call_batching` | **Batch tool calls** (Workspace and tools). Ask models to send several tool calls at once. | `true`, `false` | on | `BIOROUTER_TOOL_CALL_BATCHING` in `config.yaml` | V | direct |
| `advanced.persist_undo` | **Keep edit undo history** (Workspace and tools). Keep the editor's undo history across restarts. | `true`, `false` | on | `BIOROUTER_PERSIST_UNDO` in `config.yaml` | V | direct |
| `advanced.todo_max_items` | **Todo list length** (Workspace and tools). Items a chat's todo list may hold. | 1 to 100000, items | `200` | `BIOROUTER_TODO_MAX_ITEMS` in `config.yaml` | V | direct |
| `advanced.todo_max_chars` | **Todo list size** (Workspace and tools). Characters a chat's todo list may hold. | 1 to 10000000, characters | `50000` | `BIOROUTER_TODO_MAX_CHARS` in `config.yaml` | V | direct |
| `advanced.checkpoint_ignore` | **Checkpoint ignore list** (Workspace and tools). Patterns for files checkpoints leave out. | a list of paths | empty | `BIOROUTER_CHECKPOINT_IGNORE` in `config.yaml` | X | any change needs approval |
| `advanced.checkpoint_max_file` | **Largest checkpointed file** (Workspace and tools). Megabytes above which a file is not checkpointed. | 1 to 102400, megabytes | `2` | `BIOROUTER_CHECKPOINT_MAX_FILE_MB` in `config.yaml` | X | lowering needs approval |
| `advanced.checkpoint_max_tree` | **Largest checkpointed folder** (Workspace and tools). Megabytes above which a folder is not checkpointed. | 1 to 1048576, megabytes | `512` | `BIOROUTER_CHECKPOINT_MAX_TREE_MB` in `config.yaml` | X | lowering needs approval |
| `advanced.shell_foreground_timeout` | **Shell command timeout** (Workspace and tools). Seconds a foreground shell command may run. 0 removes the limit. | 0 to 86400, seconds, 0 means unlimited | `240` | `BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS` in `config.yaml` | $ | raising or 0 needs approval |
| `advanced.loop_max_runs` | **Loop run limit** (Workspace and tools). How many times a /loop job runs before it stops. | 1 to 100000, runs | `100` | `BIOROUTER_LOOP_MAX_RUNS` in `config.yaml` | $ | raising needs approval |
| `advanced.http_timeout` | **Request timeout** (Network). Request timeout in seconds for requests to model providers. | 1 to 86400, seconds | `1800` | `BIOROUTER_HTTP_TIMEOUT_SECS` in `config.yaml` | $ | raising needs approval |
| `advanced.http_connect_timeout` | **Connect timeout** (Network). Connect timeout in seconds for requests to model providers. | 1 to 3600, seconds | `15` | `BIOROUTER_HTTP_CONNECT_TIMEOUT_SECS` in `config.yaml` | $ | raising needs approval |
| `advanced.http_read_timeout` | **Read timeout** (Network). Seconds a reply from a model provider may go silent. Unset, the longer of 300 and the provider's own timeout. | 1 to 86400, seconds | `300` | `BIOROUTER_HTTP_READ_TIMEOUT_SECS` in `config.yaml` | $ | raising needs approval |

## Elsewhere

Area `elsewhere`: owned by other tools.

| Id | Setting | Values | Default | Stored in | Class | Approval |
|----|---------|--------|---------|-----------|-------|----------|
| `elsewhere.default_model` | **Default model**. The model new chats use. Models > In use. |  |  | `models__change` `set_default` | X | use `models__change` |
| `elsewhere.model_options` | **Model options**. Temperature, context limit, output limit, tool shim, thinking budget, and the embedding, editor and planner models. Settings > Advanced > Configuration. |  |  |  | X | only the person |
| `elsewhere.providers` | **Providers**. Model providers and their sign-in. Models > Chat models. |  |  | `models__change` `set_up_provider` | X | use `models__change` |
| `elsewhere.worker_model` | **Default worker model**. The model subagents use. Models > In use. |  |  | `models__change` `set_worker` | $ | use `models__change` |
| `elsewhere.crew_task_model` | **Crew tasks model**. The model Crew tasks use. Models > In use. |  |  | `models__change` `set_crew_task_model` | $ | use `models__change` |
| `elsewhere.decision_model` | **Decision models**. The models that decide for monitors and gates. Models > Decision models. |  |  |  | $ | only the person |
| `elsewhere.local_models` | **Local models**. Install, warm up or delete local models. Models > Chat models > Downloaded models. |  |  |  | D | only the person |
| `elsewhere.speech_model` | **Speech model**. Install, update, use or remove a speech model; test speed and microphone. Models > Speech models. |  |  |  | D | only the person |
| `elsewhere.speech_model_folder` | **Speech model folder**. Show or rescan the speech models folder. Models > Speech models. |  |  |  | V | only the person |
| `elsewhere.skills` | **Skills**. Turn a skill on or off. |  |  | `skills__setSkillEnabled` | V | use `skills__setSkillEnabled` |
| `elsewhere.skill_updates` | **Skill updates**. Stop, resume or restore automatic updates of one skill. |  |  | `skills__updateSkills` | V | use `skills__updateSkills` |
| `elsewhere.skill_update_history` | **Skill update history**. What changed in each skill update. |  |  |  | V | only the person |
| `elsewhere.extensions` | **Extensions**. Install, turn on or off, or remove an extension. |  |  | `extensionmanager__manage_extensions` | P | use `extensionmanager__manage_extensions` |
| `elsewhere.knowledge` | **Knowledge bases**. Create, choose or change a knowledge base. |  |  | `knowledge tools` | X | use `knowledge tools` |
| `elsewhere.crew` | **Crew**. Crew workspaces and members. |  |  | `crew tools` | X | use `crew tools` |
| `elsewhere.schedules` | **Schedules**. Create, pause or delete scheduled runs. |  |  | `schedule tools` | P | use `schedule tools` |
| `elsewhere.workflows` | **Workflows**. Workflows and their runs. |  |  |  | V | only the person |
| `elsewhere.applications` | **Applications**. Applications and their permissions. |  |  | `agent_drafter tools` | P | use `agent_drafter tools` |
| `elsewhere.memory` | **Memory**. What Biorouter remembers. Settings > Advanced > Memory. |  |  | `memory tools` | V | use `memory tools` |
| `elsewhere.folder_access` | **Folder access**. Folders a chat may reach. |  |  |  | P | only the person |
| `elsewhere.monitors` | **Monitors**. A chat's decision monitors. |  |  |  | $ | only the person |
| `elsewhere.working_folder` | **Working folder**. The folder a chat works in; fixed once it has a message. |  |  |  | V | only the person |
| `elsewhere.updates` | **Updates**. Check for updates, restart to update, or download Biorouter. Settings > Advanced > About. |  |  |  | D | only the person |
| `elsewhere.usage_report` | **Usage and cost report**. See what was spent by model, provider, chat or day, for any period, and export it. Settings > Usage and cost. |  |  |  | D | only the person |
| `elsewhere.copilot_setup` | **Copilot setup**. Grant Biorouter Copilot the computer's permissions. Settings > Advanced > New chats start with. |  |  |  | X | only the person |
| `elsewhere.notifications` | **Notifications**. The computer's notification settings for Biorouter. Settings > Advanced > Notifications. |  |  |  | V | only the person |
| `elsewhere.privacy_notice` | **First-run privacy notice**. The privacy notice shown at first run. Settings > Privacy. |  |  |  | X | only the person |
| `elsewhere.window_zoom` | **Window zoom**. Not a setting: View > Actual Size, Zoom In or Zoom Out. |  |  |  | V | only the person |
| `elsewhere.keyboard_shortcuts` | **Keyboard shortcuts**. Press ⌘/ or Ctrl+/ for the list. Only the fn key and the one for Dictate to clipboard can be changed. |  |  |  | V | only the person |
| `elsewhere.reset_data` | **Reset data**. Delete applications, knowledge, skills, schedules, workflows or history. Settings > Reset. |  |  |  | D | only the person |
| `elsewhere.reset_provider` | **Reset provider and model**. Forget the configured provider and model. Settings > Reset. |  |  |  | D | only the person |
| `elsewhere.chrome_import` | **Import from Chrome**. Bring Chrome's cookies and sign-ins into the Biorouter Browser. Settings > Advanced > Browser. |  |  |  | X | only the person |
| `elsewhere.remove_imported_data` | **Remove imported data**. Remove what was imported from Chrome. Settings > Advanced > Browser. |  |  |  | D | only the person |
| `elsewhere.project_hints` | **Project hints**. The .biorouterhints file in a chat's folder. Settings > Advanced > Project hints. |  |  |  | P | only the person |
| `elsewhere.configuration_editor` | **Configuration editor**. Any configuration key the registry does not list. Settings > Advanced > Configuration. |  |  |  | X | only the person |

## Related documentation

- [Configuration file reference](config-file-reference.md): the `config.yaml` file most of these settings are stored in.
- [Environment variables](environment-variables.md): the variables that override a setting for one run, and the ones a chat can never set.
- [Managed policy](../security/managed-policy.md): what an administrator can lock, which no chat can change.
- [Changing settings from a chat](../agent-loop/changing-settings-from-a-chat.md): asking a chat to change a setting, its card, and Undo.
