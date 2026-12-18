# Biorouter Copilot capability

> **What this is.** The reference for Biorouter Copilot, the built-in capability that observes and
> controls native apps: its tools, what it refuses, how approval works, where a model is offered it
> and what each platform needs.
> **Status:** Current for Biorouter 1.94.6, where Copilot runs on the agent-desktop engine. Offered
> to a model only where it can work since 2026-12-17.
> **Audience:** people using Biorouter Copilot, and developers changing it.

Biorouter Copilot (`computercontroller`) observes and controls native applications on the computer that runs Biorouter's backend, through Biorouter's bundled native engine. It is the built-in capability for native applications and the desktop. Web fetching and document processing are provided separately by [Web & Documents](web-documents.md).

Biorouter Copilot operates native apps, the operating system and file dialogs on this computer. For anything on a web page (open, search, read, fill, click, drag, download) use the [Biorouter Browser](browser.md). Use Copilot on a web browser only when the person asks for their own browser window, tabs or profile. A decline in one capability is not consent in the other, and one Stop ends both.

## Tools

| Tool | Purpose | Needs |
| --- | --- | --- |
| `list_apps` | List the running apps Copilot can observe. | Looking |
| `get_app_state` | Read an app's window as lines of references (such as `@s1abc:e4`), roles, names and values, optionally with a screenshot. | Looking |
| `find_elements` | Find elements in a large window by role, name, text or value. | Looking |
| `wait_for` | Wait up to 30 seconds for an element, its disappearance, some text or a window title. | Looking |
| `screen_capture` | Screenshot one app's window, a window by id or a display, or list windows and displays. | Looking |
| `scroll` | Scroll an element by reference. | Looking (control on Linux X11, where it moves the real pointer) |
| `perform_secondary_action` | Expand, collapse or scroll an element into view (looking); show its menu, toggle, check, uncheck, select, focus or clear it (control). | Looking or control |
| `click` | Click a reference, or click at pixels of the app's latest screenshot. | Control |
| `drag` | Drag and drop with the real pointer, between references or screenshot pixels. | Control |
| `type_text` | Type text into a text field by reference. | Control |
| `press_key` | Press a key or combination in an app. | Control |
| `set_value` | Set an element's value directly. | Control |
| `open_app` | Open an app by name or bundle identifier, or bring it forward. | Control |

Observe first, act only on references from the latest observation, and observe again after anything changes. A reference from an older observation, another request or another chat is refused. Every action result says whether it was delivered and verified; an action whose outcome was uncertain, timed out or was stopped is never repeated, and the next action on that app needs a new observation.

Some actions use physical input: a double or triple click, a click at coordinates, `drag`, and on some systems typing, focus or scrolling. They move the person's real pointer and can bring a window forward. Biorouter decides this from a fixed table per operating system; the model has no option to change it, and a failed action is never retried with physical input.

### Drag and drop

`drag` presses at the source, moves and releases over the destination with real pointer events. Within one app it works on macOS, Windows and Linux X11. On Linux X11 it is measured: dragging a list item onto another reorders the list, and text dragged from one window lands in a text field of another ([fixture acceptance](../../testing/copilot-fixture-acceptance.md)); the Windows and macOS drives have not run yet. Between two apps some targets ignore it, and dropping a file from Finder or Explorer works only as the same gesture on the file. With `verify` (a `role:text` such as `listitem:Report.txt`), the result says whether that element appeared at the destination; without it, observe the destination before relying on the drop. Linux Wayland has no pointer input, so `drag` is unavailable there. Drag and drop on a web page is the Biorouter Browser's `browser_drag`.

## What Copilot refuses

These are checked before anything runs, whatever the person allowed:

- Biorouter's own windows and processes, including the terminal running the Biorouter CLI.
- The lock screen, sign-in and secure desktops, system security and password prompts, and the system's own password stores (Keychain Access and Passwords on macOS, Seahorse on Linux).
- A screenshot of a whole display while a Biorouter window, a security prompt or one of those password stores is on that display; capture an app window instead.
- Password fields: Copilot never types into, sets or clears them, and never reads their values.
- Keys and text while macOS secure keyboard input is on. Windows and Linux have no such flag, so there keys are refused while a password field Copilot has seen in that app during the request has the keyboard; a password field that appeared after its last look is not seen.
- Text that looks like a secret (private keys, cloud keys, provider credentials).
- Typing, keys or drops in terminal apps, which would run commands outside the Developer tools.
- Changes in privacy, security, users and sign-in settings; Copilot can still read them.
- The clipboard, notifications, quitting apps, rearranging windows and launching an app with options or a debugging port: none of these is in the tool set.

## Approval and privacy

Enable Biorouter Copilot in Settings → Advanced → New chats start with, or with `biorouter configure`. Enabling it does not approve desktop access. On the first Copilot call of a request, Biorouter asks the person, naming the model, provider, destination and computer. The card above the composer offers **Allow** (look and control), **Only let it look** and **Cancel**; the terminal asks the same and starts on Deny. While Copilot is active the card says which was allowed. Under look only, a call that would change anything fails with a sentence telling the model to describe the change instead, and no second card appears. The grant lasts until the reply finishes or the person stops it; a new request asks again. Only a Biorouter window that holds the chat shows the card, so in a chat no window holds (one driven by `biorouter session send` or by another chat, or a subagent whose tab is not open) a call that would need the card is refused at once with that reason, rather than waiting for an answer nobody can give. In the CLI's own process the terminal asks only for the chat the person is in, so a subagent's call there is refused at once too. Stop or revoke ends the running command, gives an interrupted gesture a moment to release the pointer, and deletes the request's stored observations. Operating system Accessibility and Screen Recording permissions are separate prerequisites, granted to Biorouter Copilot and never to Biorouter itself.

Public model approval says that screenshots and app text go to the provider. Private model approval names the actual provider and deployment; private does not always mean on the device. Each chat and request has its own stored observations and references, deleted when the request ends. Private and public chats never share observations or grants, but they operate the same physical desktop, so material left visible can appear in a new capture, and a private to public handoff pauses for acknowledgement before capture.

The target is the backend host. A browser connected to `biorouter serve` does not grant access to the browser user's computer. A missing runtime, a denied permission, no desktop or an unsupported action produces an explicit error; never bypass it with a script or loop on approval requests.

## Where Copilot is offered

A model is offered Copilot's tools only on a computer where Copilot can work. Its builtin entry gives one of three answers each time a model's tool list or system prompt is built, and again when a call is dispatched (`Support`, `crates/biorouter-mcp/src/lib.rs:90`; `machine_supported`, `crates/biorouter-mcp/src/computer_use/support.rs:160`):

| Answer | When | What the model gets |
| --- | --- | --- |
| Offered | every check below passes, or an answer could not be read in time | the tools and the Biorouter Copilot section of the system prompt |
| Not yet allowed | macOS only: Copilot can work, and the operating system has not yet granted it Accessibility or Screen Recording (setup asks for both) | no tools; the section keeps one sentence, "Biorouter Copilot is installed but not yet allowed on this computer; the person turns it on in Settings, under Biorouter Copilot: Check setup, then Request access." (`NOT_ALLOWED_YET`, `support.rs:32`) |
| Cannot work here | the runtime is missing or does not match this copy of Biorouter, or on Linux there is no desktop session or at-spi2-core is older than 2.52 | no tools and no section |

The checks run in this order, each only while the answer still depends on it (`decide_machine`, `support.rs:106`):

1. The runtime that ships with Biorouter, on every operating system: missing, or not matching this copy of Biorouter (`MISSING_RUNTIME` and `INCOMPATIBLE_RUNTIME`, `support.rs:36` and `:38`).
2. On Linux, a desktop session reachable from Biorouter's backend: a session bus (`DBUS_SESSION_BUS_ADDRESS`) and a display (`DISPLAY` or `WAYLAND_DISPLAY`) (`linux_desktop_reachable`, `support.rs:99`).
3. On Linux, at-spi2-core 2.52 or newer, as `dpkg-query`, `rpm` or `pacman` reports it (`atspi_read`, `crates/biorouter-mcp/src/computer_use/linux.rs:52`). A version none of them reports counts as too old, as setup's own check counts it; a read that takes longer than 2 seconds offers the tools (`atspi_shortfall`, `support.rs:89`).
4. On macOS, the person's grants, read through setup's own readiness answer (`grant_now`, `support.rs:230`). Windows needs no grant.

The first three are decided once per process, and a "cannot work here" answer is logged once as a warning, "Biorouter Copilot's tools are not offered to models", with its reason (`machine_wide`, `support.rs:185`); so a newer at-spi2-core or a desktop session takes effect when Biorouter restarts. The macOS grants are read again for every tool list, from the answer setup keeps for 30 seconds (`READINESS_MAX_AGE`, `crates/biorouter-mcp/src/computer_use/mod.rs:1887`). **Check again** and **Request access** in setup read afresh and renew that answer for every reader, so a person who allows Copilot gets its tools in their next new chat without restarting Biorouter. `a_copilot_grant_reaches_the_next_roster_without_a_restart` (`crates/biorouter/src/agents/extension_manager.rs:9416`) holds that through the path a chat takes: Copilot's own answer, the kept answer and **Request access**, read by the four model-facing listers, with only the operating system's answers stood in for (`test_support::StandInMac`), so it runs on every OS.

Where Copilot is not offered:

- Its tools are left out of every list a model sees, the Code Execution script catalogue included (`retain_machine_supported`, `crates/biorouter/src/agents/extension_manager.rs:4548`, which the four model-facing listers call).
- Its capability section is dropped, or keeps the one sentence (`extensions_prompt_view`, `extension_manager.rs:3861`), and the system prompt's Biorouter Copilot section goes with its tools (`crates/biorouter/src/prompts/system.md:185`). The prompt's advice for a chat with no Biorouter Browser stands on its own: use `webdocuments` `web_scrape` for a public page's text, or tell the person the browser is not available (`system.md:180`).
- A call is refused at dispatch with the same sentence, before any consent card can be raised (`builtin_refusal`, `extension_manager.rs:4561`, asked at `extension_manager.rs:5742`).
- The system prompt's tool state header says, in one sentence, that the screen, its windows and apps are never captured, read, clicked or typed into through the shell or a script, and that where no listed tool does it the model says so and tells the person how to do it themselves (`crates/biorouter/src/prompts/system_tool_state.md:9`). The sentence names no capability and points to no setup, so it never brings Copilot back where Copilot is hidden, and in the tool state a not yet allowed Copilot is still mentioned only by its own note. The rule used to live only in the Biorouter Copilot section, so once that section was hidden, a model with a direct shell named the front app with `osascript`. The header is in the stock, small-local and composed prompts, and the small-local overlay adds no desktop line of its own, so the rule is said once; a delegated child's own template says the same for a missing or denied tool (`crates/biorouter/src/prompts/subagent_system.md:86`).

The permission editors (Settings and `biorouter configure`) still list every Copilot tool, so a person can set their permissions and an allowlist can still name them (`the_permission_editor_still_lists_an_unsupported_builtin`, `extension_manager.rs:9515`; `only_model_listers_hide_unsupported_builtins`, `extension_manager.rs:9537`).

The one sentence a not yet allowed Copilot keeps has a token ceiling: the first-request budget's `desktop-copilot-not-allowed` roster opens a desktop chat with Copilot installed but not allowed, so a longer sentence, or Copilot's tools coming back in that state, fails a test on every OS ([The first-request budget](../../testing/first-request-budget.md)).

Offering is not a security decision. Consent, the readiness check at call time and the refusals above still decide every call, which is why an answer that cannot be read in time offers the tools rather than hiding them.

## Platform prerequisites and current limits

| Platform | Prerequisites | Current limits |
| --- | --- | --- |
| macOS | macOS 13 or later; Accessibility for Biorouter Copilot, and Screen Recording for screenshots. **Request access** in Copilot's setup has macOS ask for both by name; it may also ask about System Events, which Copilot does not use, so that one can be refused. | Permission continuity after upgrades and signed package installation require release validation. |
| Windows | An interactive signed-in desktop. | No UAC, secure desktop or sign-in screen control and no automatic elevation; an app running as administrator can be read but not driven. |
| Linux X11 | An active desktop session with its session bus and `at-spi2-core` 2.52 or newer (Ubuntu 24.04 or later). | Older accessibility bridges can crash the controlled app, so Copilot's tools are not offered there ([Where Copilot is offered](#where-copilot-is-offered)). Application accessibility support varies. |
| Linux Wayland | As for X11. | No pointer input: coordinate clicks and `drag` are unavailable. Keys need the compositor's remote desktop support, which asks the person. |
| Headless service or container | A desktop session explicitly available to the backend. | No desktop means Biorouter Copilot is unavailable. Ordinary chat and Web & Documents remain independent. |

Use the readiness check in Settings or `biorouter doctor` to see what is available on the actual host.

## Native runtime

Biorouter Copilot works independently of Developer and Web & Documents. Its engine is built from a pinned, vendored copy of an open source desktop automation tool (see `NOTICE`) and runs once per operation with a cleared environment and a private working folder for the request. Biorouter 1.91 to 1.94.5 used a different engine, Open Computer Use, retired in 1.94.6; after an update on macOS, Biorouter ends that engine's background process if it is still running from the same installation. The previous script-driven controller and Developer capture tools have been removed, with no compatibility aliases or script fallback. Stored workflows that used element indexes must use references from `get_app_state` instead.

## Related documentation

- [Developer](developer.md): code, shell, and file tools.
- [Web & Documents](web-documents.md): URL and document utilities.
- [Biorouter Browser](browser.md): web pages in the chat's side panel, the capability Copilot hands web work to.
- [Permission modes](../../security/permission-modes.md): ordinary tool approval behavior.
- [Copilot on agent-desktop](../../design/copilot-agent-desktop.md): the design of the engine, the safety layer and the tests.
- [Biorouter Copilot fixture acceptance](../../testing/copilot-fixture-acceptance.md): how Copilot is driven against real fixture apps, drag and drop included, and what has been measured.
- [The first-request budget](../../testing/first-request-budget.md): how a roster's tool count is measured with Copilot offered and with it hidden.
