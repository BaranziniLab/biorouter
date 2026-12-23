# Biorouter ACP v1 stdio contract

> **What this is.** The contract a client follows to host a Biorouter agent over the Agent Client Protocol on stdio: launch modes, session setup, streaming a turn, chat names and models, optional A2UI displays, and how breaking changes will be announced.
> **Status:** Current. The notice policy under "Compatibility and migration" is proposed and awaits maintainer approval.
> **Audience:** developers writing an editor, notebook or other tool that launches `biorouter acp`.

Use [`biorouter acp`](../cli/command-reference.md#acp) to host a Biorouter agent in a trusted local client. Send one UTF-8 JSON-RPC 2.0 message per line on stdin and read replies, requests and notifications from stdout. Keep stderr separate. This contract covers stdio. WebSocket clients have separate restrictions and cannot launch local MCP processes.

## Choose the tool source

- Use `biorouter acp` for an editor or the [Jupyter AI persona](jupyter-ai-persona.md) that should inherit enabled profile extensions.
- Use `biorouter acp --only-extensions developer,todo` to load only some of the enabled profile extensions. See [Limit the profile's extensions](#limit-the-profiles-extensions).
- Use `biorouter acp --extensions client-only` when the host determines the tool set, for example a graph explorer. This skips profile extensions even when the host sends an empty list. It still uses the configured model provider and the usual permission checks. Only pass trusted server commands and endpoints. This mode also excludes Biorouter’s Code Execution wrapper and automatic helpers. It does not change features built into the selected model provider.

Give each session the **complete** `mcpServers` list on both `session/new` and `session/load`. Use unique server names within a session, including profile extensions in the default mode. Resolve conflicts before retrying. Different sessions in the same process can reuse a name with different connections. Loading a chat restores history and uses the newly supplied servers. Previous messages and tool results may still describe the old graph. Start a new chat when switching projects.

### Limit the profile's extensions

`--only-extensions` takes a comma-separated list of names or IDs, as the Extensions page and `config.yaml` show them. It can only take away:

- An extension that is switched off in Biorouter stays off, even if the list names it. The log says so.
- Built-in capabilities count too. For example, leave out `workspace` and the agent has no subagents. Leave out `skills` and it has no skills.
- An empty value loads no profile extensions.
- A name that Biorouter does not have stops the launch with a message on stderr that lists the names it does have.
- The agent cannot add an extension that is not on the list during a chat, and its subagents cannot either.
- MCP servers in `mcpServers` still load.

The list applies to every chat of that process. It limits tools and is not a sandbox: an agent with a shell can still run programs.

A scheduled run is a chat of its own with all of the profile's extensions. So `/loop` and `/schedule` are not available with `--only-extensions` or `--extensions client-only`, and answer with a sentence that says so. Schedules made elsewhere are not changed. Manage them in the Biorouter app or with `biorouter schedule`.

The flag conflicts with `--extensions client-only`, `--with-builtin` and `--ws`.

### What a saved chat reopens with

Each chat keeps its own extensions. A new chat starts with the enabled profile extensions, read when the chat opens. If the person or the agent switches one off in that chat, it stays off when `session/load` opens the chat again. An extension installed later is not added to an older chat, and neither is one that `--only-extensions` left out when the chat was created. To give the chat one of those, ask the agent to enable it or switch it on for that chat in the Biorouter app.

A saved chat never brings back an extension that has since been switched off in Biorouter or left out of `--only-extensions`. The chat keeps its choice, so the extension returns when it is allowed again. A chat with no saved list, as most from before Biorouter 1.96.1 are, opens with the profile's extensions.

### When an extension does not start

The chat opens without it. The next prompt begins with one notice that names each extension that failed and gives a short reason. The same failure is not repeated in other chats of that process. A server from `mcpServers` that fails still refuses `session/new` or `session/load`.

### Idle chats

An extension is usually a program that runs as long as its chat is open. When a chat has had no turn for 30 minutes, Biorouter stops its extensions, including the servers from `mcpServers`. The session stays open. The next prompt starts them again with the same model, folder, approval mode and extensions, so its first reply can take longer. Anything a server kept only in memory is gone.

If a server from `mcpServers` does not start again, the prompt answers `end_turn` with the code `tools_not_started`, and the chat says that the message was not sent. The next prompt tries again.

A chat keeps its extensions while it has a running turn, a waiting approval, a background job or a schedule of its own. If a job outlasts its turn, the chat keeps them until a later turn has ended with no job running.

## Connect and start a chat

Send `initialize` first. Include both name and version in `clientInfo`, or omit that object. The example opts in to automatic title notifications. Omit the `_meta` flag if the client cannot handle `session_info_update`.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{},"_meta":{"org.biorouter/session-info-update":true},"clientInfo":{"name":"explorer","title":"Example Explorer","version":"1.0.0"}}}
```

Check the returned `protocolVersion` and `agentCapabilities`. Record `agentInfo.version` for diagnostics. Biorouter accepts `authenticate` but advertises no authentication methods. Configure provider access before launch.

| Capability | Client behavior |
| --- | --- |
| `loadSession` | Use `session/load` with the saved `sessionId`, `cwd` and current `mcpServers`. |
| `mcpCapabilities.http` | Streamable HTTP is available in addition to stdio MCP. Legacy SSE is unsupported. |
| `promptCapabilities.image`, `promptCapabilities.embeddedContext` | Send text, images or embedded resources. Audio is unsupported. |
| `sessionCapabilities.title` | When present, offer `session/set_title` for chats created through ACP. |
| `configOptions` in the new or load result | Offer a model selector only when the session returns a model option. |

Replace the example directory and endpoint with an existing absolute project directory and a running server. An invalid working directory on creation falls back to the process directory.

```json
{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/work/demo","mcpServers":[{"type":"http","name":"graph","url":"http://127.0.0.1:8080/mcp","headers":[]}],"_meta":{"org.biorouter/project":{"id":"demo-1","name":"Demo graph"},"org.biorouter/topic":"Connected records"}}}
```

Use the returned `sessionId` in place of `s1` below. Wait for each response before sending the next request in these examples.

```json
{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"s1","prompt":[{"type":"text","text":"Which records link to the selected node?"}]}}
```

Biorouter tells the model that the person reads the chat in another program, so it does not point to parts of the Biorouter app. The model also learns that the shell and file tools start in the chat's `cwd`. Your own server may resolve relative paths from another folder, so say so in its tool descriptions or use absolute paths. A client that sets `BIOROUTER_ACP_CLIENT=jupyter-ai` gets a note about JupyterLab: notebook tools resolve relative paths from the folder JupyterLab was started in.

Pass current graph, selection and mode on each turn as needed. MCP initialization instructions can be filtered or shortened. Keep credentials out of messages, labels, command arguments and logs. Supply connection secrets through dedicated server headers or environment fields on each connection.

## Names and models

The optional Biorouter `_meta` fields describe a chat. They do not select tools or authorize access. On creation, supply a stable nonsecret project `id` (1–64 ASCII letters, digits, dots, underscores or hyphens, with at least one letter or digit) and a short display `name`. Labels and IDs that resemble credentials may be discarded. Biorouter prefers a clean `clientInfo.title`, then `clientInfo.name`, then “ACP”. The desktop groups used ACP chats by client and project. Reopening an ordinary chat through ACP preserves its origin.

Supply `org.biorouter/topic` on creation or the first prompt for a short suggested title. Biorouter can also use a clearly separated first question. Automatic naming filters out likely instructions, paths and sensitive text. The fallback combines the client label, UTC creation time and numeric session suffix, for example `Explorer · Dec 12, 20:31 UTC · 42`. An explicit title takes precedence over automatic naming.

```json
{"jsonrpc":"2.0","id":4,"method":"session/set_title","params":{"sessionId":"s1","title":"Connections in the demo graph"}}
```

Only chats with a recorded ACP origin can be renamed over ACP. Loading an ordinary chat or a legacy chat with unknown origin does not grant rename access. If the request is declined, keep the client label local. On success, use the returned `title`. Biorouter normalizes whitespace, limits explicit titles to 80 Unicode characters and rejects blank titles and invisible control characters. Keep credentials out of titles.

A successful explicit rename also sends `session/update` with `update.sessionUpdate` set to `session_info_update` and the saved `update.title`. Automatic title changes send this notification only if the client opted in at initialization.

For model selection, find the `select` option with `category: "model"` and `id: "model"`. Display its `currentValue` using the matching option name. Replace `example-model` with an exact advertised `options[].value` for the current provider and account.

```json
{"jsonrpc":"2.0","id":5,"method":"session/set_config_option","params":{"sessionId":"s1","configId":"model","value":"example-model"}}
```

Some providers return only the current model. Hide the selector when there is no alternative. If the account or destination changes during a live session, a switch can fail. Reconnect after confirming the intended account. External coding agents manage their own sign-in.

A switch requested mid-turn waits for the turn to finish. Continue servicing permission requests while waiting for the response, then replace the entire option list with the returned `configOptions`. The choice survives reload without changing other chats or the global default. An invalid selection leaves the previous choice intact. Provider access and billing limits still apply.

WebSocket clients always use the server’s configured provider and model. Only an empty chat with no saved provider or model can adopt that configuration. Use stdio for an imported transcript without an account binding. Reconnect to the same running server to resume it. Restarting the server or rebinding the chat elsewhere ends WebSocket access, even if the provider, model and named profile still look the same. Those labels alone cannot identify which credentials the server would use.

If verification fails, `session/load` returns `-32602` before connecting tools or replaying history. The saved choice stays intact. An already connected client’s next prompt also fails after a rebind. Reopen the chat over stdio or start a new WebSocket chat.

## Stream a turn

Keep reading while a prompt is pending. Route `session/update` by session and merge `tool_call` and `tool_call_update` by `toolCallId`.

- Treat missing status on a `tool_call` as `pending`. Every `tool_call_update` carries a status. The optional `rawInput` preview can show short search terms, paths, labels and paging values. It omits other fields and masks recognized credentials. A query can still contain private text or an unmarked secret. Keep previews in the trusted chat and out of logs and analytics.
- Start live activity on `in_progress` after approval when required. Nested Code Execution work may change the enclosing call's title, at most once a second. Clear activity on `completed`, `failed` or turn termination. During `session/load`, render replayed events as history.
- To stop a turn, send a `session/cancel` notification with `params` equal to `{"sessionId":"s1"}` and no request ID. Await the original prompt response with `stopReason: "cancelled"`. The chat then ends on "The person canceled this turn before it finished.", which `session/load` repeats. The model also reads which tool calls were still running, in a note that `session/load` does not send you.
- A prompt sent while another runs waits its turn, in the order it arrived. A chat holds 8 waiting prompts and refuses the next with `-32602` and `Session busy`. `session/cancel` stops the running turn and drops the waiting ones. Each of them answers `cancelled`, and a dropped message is not added to the chat.

### Finished tool calls

The last `tool_call_update` of a call carries its name, `kind`, `status`, `locations` and output.

- `kind` is `read` or `edit` for the text editor, `execute` for the shell, and otherwise left at `other`.
- `content` holds the whole output. `rawOutput` repeats its text, up to 20,000 characters, for clients that draw only that field.
- For a script, `content` begins with the steps it took: the tool names, the files they named, which steps failed and which were not run because they were not allowed or not approved. `locations` leaves out the files of steps that were not run.
- Commands, scripts and edited text are left out. An approval card is the one place that shows them.
- A call that could not run is `failed`, and `content` says why.
- A call the model sent badly is already `failed` in its first message, titled "Tool call not accepted". Nothing ran, and no update has to follow.

### Approval cards

Biorouter sends the call's whole input in `rawInput` before `session/request_permission`, with recognized credentials masked. The request itself carries the exact arguments. Never infer consent from a preview.

- The title starts with "Needs approval" and gives a short reason when a safety check raised the card.
- Offer only the choices in `options`. The lasting choices apply to every chat, and their labels say so. A card raised by a safety check offers **Allow once** and **Decline** only.
- Reply with the `optionId` you were given. An answer that was not offered counts as no answer. The call does not run and the chat says so.
- An action inside a script gets a row of its own, which ends as "Allowed", "Declined", "Expired" or "Not run".
- Some approvals need proof that a person acted, which this protocol cannot give. Biorouter declines those at once, and the chat says to use the desktop app.
- A request for a folder outside the chat's own is refused at once. See [folder access over ACP](../security/folder-access.md#over-acp).

### Waiting and turns that stop early

After a minute with nothing to show, Biorouter sends one `tool_call` titled "Waiting for the model (1 min)" or "Waiting for your approval (1 min)". Its title counts up each minute, and it ends as `completed` when something arrives. The line is live only and `session/load` does not repeat it.

When the connection drops while the model is still sending a tool call, Biorouter asks once more by itself. The start of the reply that was cut off stays in your view, followed by a `failed` call titled "Tool call not accepted". The next reply comes after it.

Biorouter's own notices arrive as `agent_message_chunk` text on a line of their own. When a turn stops before it finishes, one of them says why. The prompt still answers `end_turn`, with this value beside it:

```json
{"stopReason":"end_turn","_meta":{"org.biorouter/turn-end":{"outcome":"failed","code":"provider_failure","retryable":true}}}
```

Offer a retry when `retryable` is true. Files that earlier steps changed stay changed. An ordinary turn has no `org.biorouter/turn-end`.

### Ending the process

Send `SIGTERM` or `SIGINT` to end `biorouter acp`, and give it five seconds. It stops every running turn, ends their commands and the chats' background jobs, and exits within four seconds. Its exit status is 143 after `SIGTERM` and 130 after `SIGINT`, as a shell reports them. A second signal changes nothing, so sending both is safe. Always send the signal, because closing the connection alone does not end running work: over stdio a running prompt goes on for up to 30 seconds before the process exits, and a background job goes on after that. Shell commands run in process groups of their own, so signaling the process group does not reach them, and a process you kill with `SIGKILL` leaves them running. A prompt that was running gets no answer, because nobody canceled it. Treat the end of the process as its end.

The chat records that the turn did not finish. The person reads "Biorouter stopped before it finished this turn. Some of its steps may have run.", and `session/load` repeats it. The model reads a note of its own that names the tool calls that were still running, so it does not claim that they never ran. `session/load` does not send you that note. After a crash or `SIGKILL` the record is written before the next prompt, so the model does not take up the old request again. A prompt that failed is kept apart from the next one too, by such a note for the model alone, because the client already showed the error. The same note follows a prompt whose WebSocket client disconnected, which ends that prompt and not the server.

### Attached files

A `resource_link` with a `file://` address is read into the prompt as text. Biorouter leaves out a [protected file](../security/secret-guard.md), a file larger than 400 KB and one that is not text. The chat and the model are both told which file was left out and why.

### Tools that need the app

`code_execution__watch_job` ends a turn and lets the Biorouter app resume the chat later. An ACP connection has no such resume, so the tool is not offered. Use `wait_for`, which waits inside the turn.

`code_execution__start_transfer` is not offered either, because a transfer needs a chat that the app or its server holds. `transfer_status` and `cancel_transfer` still answer for a transfer that the chat started there.

Malformed parameters on a recognized request return `-32602` with the request ID. Use `error.data.field` when present to locate a bad field, correct it and retry on the same connection. Unknown methods return `-32601`.

## Optional A2UI displays

Plain clients receive readable text for assistant A2UI blocks and built-in display tools. Biorouter compiles standalone `<a2ui>` and `</a2ui>` Express blocks locally and accepts fenced `a2ui` JSON Lines for compatibility. The same projection applies during a live prompt and `session/load`. The stored chat retains its source. Replayed user text and thought chunks stay literal.

Plain-text choices are numbered. Reply in the conversation with your choice or field values. A generated form can suggest a reply. It cannot settle an MCP question or authorize a tool.

If a running MCP tool needs an ordinary form answer, the ACP connection has no supported way to collect it. Biorouter cancels that live request and suggests trying again in the desktop app. It does not send the form or its fields to the client. Loading a saved session does not cancel or repeat a request. Tool permissions still use ACP's permission flow.

How a question reaches each surface, ACP included, is in [asking with questions, forms and controls](../a2ui/asking.md#over-acp).

To render the local Biorouter science catalog, include this offer in `initialize` on each connection. It can share `_meta` with the independent title option.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"_meta":{"org.biorouter/a2ui":{"a2uiRendererCapabilities":{"1.0":{"supportedCatalogIds":["biorouter:science:v1"]}}}}}}
```

Check `result._meta["org.biorouter/a2ui"].a2uiAgentCapabilities["1.0"]`. Biorouter acknowledges a compatible offer with `supportedCatalogIds` containing `biorouter:science:v1` and `acceptsInlineCatalogs` set to `false`. Omit inline catalogs. An absent or incompatible offer keeps text mode.

After negotiation, `agent_message_chunk` and completed `tool_call_update` notifications may carry this value in `params.update._meta["org.biorouter/a2ui"]` alongside ordinary ACP content.

```json
{"mimeType":"application/vnd.a2ui+json","groups":[[{"version":"1.0","createSurface":{"surfaceId":"demo","catalogId":"biorouter:science:v1","components":[{"id":"root","component":"Text","text":"Three groups"}]}}]]}
```

Each group contains the ordered A2UI 1.0 messages for one complete block or tool resource. Scope each group to its session, turn, containing update and group index. Two groups can reuse a surface ID. Keep surrounding prose and warnings visible. Use the supplied text if rendering fails.

Treat all display content as untrusted. Use only local components, keep data in the chat and never follow resource addresses or execute proposed actions. A control can offer an editable draft for the user to send through the normal prompt flow. This option enables no tools, RPC methods or permissions. Keep approval and elicitation prompts separate.

## Compatibility and migration

The proposed policy is pending maintainer approval. For planned breaking changes to this documented ACP v1 stdio interface, Biorouter would give **at least 90 days’ notice** in both [GitHub Releases](https://github.com/BaranziniLab/biorouter/releases) and this guide. Each notice identifies the affected clients and deprecated behavior, gives a migration example and names the earliest removal date. Count from the later publication. Urgent security, privacy or data-loss fixes may require shorter notice. Document the reason, affected versions, effective date and mitigation in both places as soon as safe.

Clients should ignore unknown optional fields and check capabilities on every launch. New optional fields, additional methods and corrections to behavior outside this contract can ship without a deprecation window.

When upgrading a client built against Biorouter 1.95.0 or earlier, check `biorouter acp --help` for `client-only` before depending on it. `--only-extensions` is new in 1.96.1, and an older build refuses it at launch. On older builds, use a dedicated profile without overlapping extensions and a new process for each graph. If isolation is required, refuse to start on an unsupported build. Replace local model-file lookups with the returned model option. If absent, show “Biorouter default” and omit the selector. Keep titles local when the title capability is absent.

There are no scheduled removals.

## Related documentation

- [biorouter CLI command reference](../cli/command-reference.md#acp): the `biorouter acp` subcommand and its flags
- [Biorouter persona for Jupyter AI](jupyter-ai-persona.md): an adapter built on this contract
- [Asking with questions, forms and controls](../a2ui/asking.md#over-acp): how a question from a tool or the model reaches an ACP client
- [Permission modes](../security/permission-modes.md): when a tool call raises `session/request_permission`
- [Integrations with other tools](README.md): the other adapters that host a Biorouter agent
