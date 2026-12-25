# Biorouter Copilot capability

> **What this is.** The reference for Biorouter Copilot, the built-in capability that observes and
> controls native apps: its tools, what it refuses, how approval works, where a model is offered it
> and what each platform needs.
> **Status:** Current for Biorouter 1.94.6, where Copilot runs on the agent-desktop engine. Offered
> to a model only where it can work since 2026-12-17; a chat where it offers no tool is told not to
> reach the desktop through the shell since 2026-12-18, and the secret guard refuses such a
> command in every chat since the same day (wave 1e).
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
- The lock screen, sign-in and secure desktops, system security and password prompts, and password managers: the system's own (Keychain Access and Passwords on macOS, Seahorse on Linux) and common ones such as 1Password, Bitwarden and KeePassXC.
- A screenshot of a whole display while a Biorouter window, a security prompt or one of those password managers is on that display; capture an app window instead.
- [Protected fields](#protected-fields): Copilot never types into, sets, clears or drags a password, one time code, payment card or API key field, never opens its menu, and never reads its value.
- Keys while a protected field Copilot has seen in that app during the request holds the keyboard, on every system. A field that appeared after its last look is not seen. When Copilot has seen more than 32 different password fields in the app, it cannot check them all and sends no key. Reading the same window again usually does not add to that number; a field found by a search, or one whose name changed, can count again. The check may take 30 seconds. If Copilot cannot ask about every password field in that time, it sends no key and says so. Of the other protected fields it checks at most eight, those of the newest observation first, while there is time; a key can go to one it had no time to check.
- Keys and text while macOS secure keyboard entry is on. macOS says that some app holds the keyboard, not which one, so this can come from a password field elsewhere, or from Terminal or a password manager that keeps it on. The message says so, and that the field Copilot was asked to fill is not the problem.
- Text that looks like a secret (private keys, cloud keys, provider credentials).
- Typing, keys or drops in terminal apps, which would run commands outside the Developer tools.
- Changes in privacy, security, users and sign-in settings; Copilot can still read them.
- The clipboard, notifications, quitting apps, rearranging windows and launching an app with options or a debugging port: none of these is in the tool set.

### Protected fields

The rule is the one the [Biorouter Browser](browser.md#protected-fields) uses, with one difference: a desktop app tells the system which of its fields is the password field, so the kind of window counts for less beside such a field. It looks at the kind of window first:

- **Any window.** A field is protected when the system marks it as a password field, or when it was one earlier in the request and now shows its text (under another name or in another place too).
- **A window that signs you in, checks a code or takes a payment.** Every one-line box is protected unless it is plainly something else, such as a user name, an email address or an amount. One password field in a window whose only button is **Save** does not make it one, because that button may keep a document.
- **Beside a password field that the system marks as one.** There the kind of window alone does not protect a field whose name plainly says that it is for something else. "Service name", "Type" and "Project code" beside "Password" are ordinary fields. These stay protected: a field whose name asks for a secret, such as "New password" shown as text; card details beside a card number, such as "Expiry" and "Name on card"; a field with its own show or hide button; a password that is shown as text now; and, in one of the windows above, a field without a name or with one that does not say what it is for ("Code", "Again", "Enter the number"). Some names with "code" in them stay protected in those windows too, although they are for something else. "Code for the project" is one, because it reads like the code that was sent.
- **Every other window.** A field is protected only when its name as a whole asks for a password, a one time code, a card value or a key. "Quality", "Pin site infection" and "Token number" are ordinary fields. For a field without a name, the text right before it counts as its name, past a star, "(required)" or a rule such as "At least 8 characters".

A list to choose from is judged by the plain words only.

An observation shows a protected field without its value, and shows `(hidden)` where the text of something else repeats it. Copilot looks again before it takes a picture of a window, and takes none while a protected field shows its contents as text. A refusal names the field and blocks only that one.

**What this cannot stop.** An app whose elements cannot be read, and that never showed a protected field during the request, is still pictured. A picture of a whole display checks at most 12 windows. A second password or a one time code shown as text beside a hidden password is not recognized when its name does not say so in words Biorouter knows ("Duo code"). A password shown as text is not recognized when nothing names it and Copilot never saw it hidden in this request, or when the app changed most of what is written around it at the same moment. A window with more than 1,200 characters of loose text is not read as one that checks a code.

## Approval and privacy

Enable Biorouter Copilot in Settings → Advanced → New chats start with, or with `biorouter configure`. Enabling it does not approve desktop access. On the first Copilot call of a request, Biorouter asks the person, naming the model, provider, destination and computer. The card above the composer offers **Allow** (look and control), **Only let it look** and **Cancel**; the terminal offers **Deny**, **Only let it look** and **Allow**, and starts on Deny. While Copilot is active the card says which was allowed. Under look only, a call that would change anything fails with a sentence telling the model to describe the change instead, and no second card appears. The grant lasts until the reply finishes or the person stops it; a new request asks again. Only a Biorouter window that holds the chat shows the card, so in a chat no window holds (one driven by `biorouter session send` or by another chat, or a subagent whose tab is not open) a call that would need the card is refused at once with that reason, rather than waiting for an answer nobody can give. In the CLI's own process the terminal asks only for the chat the person is in, so a subagent's call there is refused at once too. Stop or revoke ends the running command, gives an interrupted gesture a moment to release the pointer, and deletes the request's stored observations. Operating system Accessibility and Screen Recording permissions are separate prerequisites, granted to Biorouter Copilot and never to Biorouter itself.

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

The first three are decided once per process, and a "cannot work here" answer is logged once as a warning, "Biorouter Copilot's tools are not offered to models", with its reason (`machine_wide`, `support.rs:185`); so a newer at-spi2-core or a desktop session takes effect when Biorouter restarts. The macOS grants are read again for every tool list, from the answer setup keeps for 30 seconds (`READINESS_MAX_AGE`, `crates/biorouter-mcp/src/computer_use/mod.rs:1887`). **Check again** and **Request access** in setup read afresh and renew that answer for every reader, so a person who allows Copilot gets its tools in their next new chat without restarting Biorouter. `a_copilot_grant_reaches_the_next_roster_without_a_restart` (`crates/biorouter/src/agents/extension_manager.rs:9440`) holds that through the path a chat takes: Copilot's own answer, the kept answer and **Request access**, read by the four model-facing listers, with only the operating system's answers stood in for (`test_support::StandInMac`), so it runs on every OS.

Where Copilot is not offered:

- Its tools are left out of every list a model sees, the Code Execution script catalogue included (`retain_machine_supported`, `crates/biorouter/src/agents/extension_manager.rs:4572`, which the four model-facing listers call).
- Its capability section is dropped, or keeps the one sentence (`extensions_prompt_view`, `extension_manager.rs:3885`), and the system prompt's Biorouter Copilot section goes with its tools (`crates/biorouter/src/prompts/system.md:185`). The prompt's advice for a chat with no Biorouter Browser stands on its own: use `webdocuments` `web_scrape` for a public page's text, or tell the person the browser is not available (`system.md:180`).
- A call is refused at dispatch with the same sentence, before any consent card can be raised (`builtin_refusal`, `extension_manager.rs:4585`, asked at `extension_manager.rs:5766`).
- The system prompt's tool state header tells the model, in one sentence, never to capture or read the screen, windows or apps, or send them clicks or keys, through the shell or a script, and, if no listed tool does it, to say so and tell the person how to do it themselves (`crates/biorouter/src/prompts/system_tool_state.md:9`; [The shell rule without Copilot](#the-shell-rule-without-copilot)).

The permission editors (Settings and `biorouter configure`) still list every Copilot tool, so a person can set their permissions and an allowlist can still name them (`the_permission_editor_still_lists_an_unsupported_builtin`, `extension_manager.rs:9539`; `only_model_listers_hide_unsupported_builtins`, `extension_manager.rs:9561`).

The one sentence a not yet allowed Copilot keeps has a token ceiling: the first-request budget's `desktop-copilot-not-allowed` roster opens a desktop chat with Copilot installed but not allowed, so a longer sentence, or Copilot's tools coming back in that state, fails a test on every OS ([The first-request budget](../../testing/first-request-budget.md)).

Offering is not a security decision. Consent, the readiness check at call time and the refusals above still decide every call, which is why an answer that cannot be read in time offers the tools rather than hiding them.

### The shell rule without Copilot

The tool state header's sentence renders whenever Copilot has no tool on this turn's list, direct or in the script catalogue (`copilot_tools_available`, `crates/biorouter/src/agents/prompt_manager.rs:770`, from `capability_has_any_tool`, `prompt_manager.rs:641`): in a chat with Copilot switched off, while it waits for its macOS grants, and on a computer where it cannot work. Where Copilot has a tool the sentence is left out, and Copilot's own text says how to use it and forbids moving a declined or stopped task to a shell or a script: its section of the stock prompt (`crates/biorouter/src/prompts/system.md:185`) and its instructions, which a composed prompt also carries (`instructions`, `crates/biorouter-mcp/src/computer_use/contract.rs:72`).

The sentence names no capability and points to no setup, so it never brings Copilot back where Copilot is hidden: in the tool state, a not yet allowed Copilot is mentioned only by its own note. It is said once. The header is in the stock prompt (`system.md:11`) and in a composed prompt's core (`crates/biorouter/src/prompts/system_core.md:1`), and the small-local overlay adds no desktop line of its own; a `replace` prompt file keeps nothing of the stock prompt, so it has no header. A delegated child reads its own template instead (`crates/biorouter/src/prompts/subagent_system.md:86`), rendered for the tools its prompt names (`render_subagent_prompt`, `crates/biorouter/src/agents/subagent_handler.rs:47`): where one of Copilot's tools is on that list the child keeps Copilot's paragraph, which also says never to replace a missing or denied Copilot tool with shell or scripting, and where none is it gets this same sentence in place of that paragraph, so a child without Copilot is not told about Copilot. The sentence costs 45 tokens in every chat that has it ([The first-request budget](../../testing/first-request-budget.md)).

The sentence has a refusal in code under it since wave 1e. In every chat, whether or not Copilot is offered or granted, the secret guard refuses a shell command or a script that captures the screen, reads which app or window is in front or lists other apps' windows, or fakes clicks or key presses, before it runs, wherever a tool call runs a command: the shell in the foreground and in the background, any extension's command or code at dispatch, a script's nested `shell()` and a Crew request (`Reason::Desktop`, `crates/biorouter-mcp/src/secret_guard/resolve.rs:192`; [Screen, front app and fake input](../../security/secret-guard.md#screen-front-app-and-fake-input)). Code handed to any tool is judged as code whatever the argument is called, so code in an extension's `source` or `applescript` argument is refused too. Its refusal names no capability, so it never brings Copilot back where Copilot is hidden, and tells the model to tell the person, who can run the command in a terminal. The sentence still matters, because it keeps the model from making the refused call at all. A shell may not start Copilot's own engine either (`Reason::CopilotEngine`, `resolve.rs:171`). The rule used to live only in the Copilot section, so once that section was hidden, a model with a direct shell named the front app with `osascript`.

`a_chat_without_copilot_is_told_not_to_script_the_desktop` (`prompt_manager.rs:1866`) checks the stock and composed prompts, default and small-local, with no Copilot entry, an empty roster, a not yet allowed note and a Copilot tool offered: the sentence appears once exactly where Copilot has no tool, and the small-local overlay names neither Copilot nor the desktop. `a_subagent_without_copilot_is_told_not_to_script_the_desktop` (`prompt_manager.rs:1958`) renders a child with a direct shell and no Copilot tool: the sentence appears once, and nothing names Copilot, the desktop, consent, handoff checks or element references. `a_subagent_with_copilot_keeps_its_guidance` (`prompt_manager.rs:1979`) renders one with a Copilot tool: Copilot's paragraph is there and the sentence is not.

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
