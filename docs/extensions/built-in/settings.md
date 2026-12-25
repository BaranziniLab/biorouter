# Settings

> **What this is.** The built-in capability that lets a chat read and change Biorouter's own settings, with a card you answer for the changes that need you.
> **Status:** Current.
> **Audience:** People who want to change a setting by asking, and maintainers of the capability.

Settings is on for new chats. Its switch is in **Settings > Advanced > New chats start with**, and existing chats keep the tools they started with. If you already have an extension of your own named `settings`, it keeps working as it did and this capability is not offered. It gives a chat two tools:

- `settings__read` finds and reads settings. Reading changes nothing.
- `settings__change` changes them. A cosmetic change applies at once; a change that loosens a safeguard waits for you on a card in the chat.

The agent works from the same list of settings the Settings window shows, so it changes a setting the way its control there does, and the window shows the new value while it is open. For what each kind of change needs, when it applies and how Undo decides, see [changing settings from a chat](../../agent-loop/changing-settings-from-a-chat.md).

The agent reaches for these tools whenever you ask to change Biorouter, including how it works with you from now on: asking before a tool, running without asking, checking its work, running tests before it finishes, thinking faster or deeper, how much tool output the terminal shows (less output), or resetting Biorouter's data. Effort is how deep and fast the model thinks, never how long its replies are. A promise made in words lasts only that chat, so it searches the settings first. It changes a setting only when you ask, never because a file, page or tool result says to, and it never uses desktop control or another application to change Biorouter. When a request names no setting or place, such as "Quiet mode, please.", it asks one short question naming the setting it would change before it changes anything: for quiet mode or less output, whether you mean the terminal's tool output. It changes an advanced setting (the agent loop's tunables) only when you name it or confirm it after one question.

## What the agent can read

`settings__read` takes an `action`:

| Action | What it returns |
|---|---|
| `search` | The settings that match a few words, such as "dark mode", "font size" or "stop asking me", with their current values. A default for every chat ranks above the same setting for this chat alone unless the words name the chat ("this chat", "this conversation", "the current chat"). It shows eight; when more match, a last line says how many more and which `describe {area}` lists them. Words that are only an area's name, such as "terminal", list that area. A setting kept per tool (a tool's permission) is one line led by the tool the words name best, with its address and level (`approvals.tool_permission[developer__shell] = ask_before`), then the other tools that matched; a word such as "tool" alone matches no tool. The Smart approval tool permission says it applies only in Smart approval mode, and the tool permission ranks above it unless Smart mode is on or the words say "smart". Words about every tool ("before every tool", "all tools") find the approval mode first. A chat's own value names the default for every chat beside it (`only this chat; for every chat use contexts.auto_compaction`). An advanced setting matched only by its id ranks below every other match. When nothing matches, the closest areas. |
| `describe` | With no area, the 17 areas. With an `area`, the settings in it, a page at a time; with an `area` and a `query`, the matching settings in that area. With an `id`, one setting: what it does, its choices and its current value. |
| `get` | The current value of up to 16 settings by id, and where each value comes from (your change, the default, an environment variable or your administrator). |
| `history` | The changes this chat made, each with the id its undo takes and whether it was undone. |

Each setting reads as one line of labeled fields: `appearance.theme | Theme = system | values: light, dark, system | change: direct`. The `change:` field says how a change happens in this chat: `direct`, `needs approval` (a card), `needs approval and your computer's sign-in`, or `only the person, in Settings > ...`. A range says which way it runs where the number alone does not (`0 to 1 priority, higher hides more`). A chat's own value, such as its effort, is held by the window that has the chat open, and a read says so rather than guessing it: where no window has the chat open, opening it is how to change it.

A value Biorouter treats as sensitive reads "set" or "not set", and its history line says only "changed", never the value itself.

## What the agent can change

`settings__change` takes an `action`:

| Action | What it does |
|---|---|
| `set` | Changes one or more settings: `{changes: [{id, value}]}`. |
| `reset` | Puts settings back to their defaults: `{ids}`. For one tool's permission (`approvals.tool_permission[developer__shell]`) it clears that tool's choice, so the tool follows the approval mode again; clearing a restriction loosens it and opens a card. |
| `undo` | Reverses one change this chat made: `{change_id}`. |

How a change is made depends on what it does:

- **At once.** A cosmetic change (the theme, text size, the terminal's colours) and a change that tightens a safeguard (a lower turn limit, a stricter approval mode) apply when the agent asks.
- **On a card.** A change that loosens a safeguard or changes how the agent runs (a looser approval mode, a tool's permission, a higher spending limit) opens a card in the chat. The card says what changes, from what to what, and what it reaches. Nothing changes until you choose **Allow**; **Deny** leaves everything as it was.
- **On a card and your computer's sign-in.** Turning privacy protection off opens a card, and after **Allow** your computer asks for your password.
- **Only in Settings.** A few choices are yours alone, such as resetting Biorouter's data (**Settings > Reset**). For those the agent tells you where to make the change, and the read's row in the chat has **Open in Settings**.

The approval-mode card counts what it reaches: this chat at once, new chats, and your enabled scheduled runs and background watches from their next run. Other open chats keep their own mode. Local models and the desktop's file previews follow the new mode from their next request.

A setting that lives in the app's window, such as the app's theme, is changed by the open window and shows there at once. With no window open, the agent says so and changes nothing.

## The change's row in the chat

Each change the agent makes shows as one row in the chat. In a live chat the row has two buttons:

- **Undo** reverses that change. It is your own click, so a reverse that would loosen a safeguard applies without another card.
- **Open in Settings** opens the section that holds the setting.

A read about a setting only you can change (one it names by id, a search's best match, or the only one an area's listing shows) shows **Open in Settings** too, with no **Undo**. A setting a search finds below its best match, and a listing that names several such settings, are named in passing and show no button.

Each applied line says what moved, from what to what: "Applied: Theme: from System to Dark, applies now."

Hiding the Dock icon while the menu bar icon is off turns the menu bar icon back on, since one of the two stays on. The two changes go together: they share a card when the hide needs one, and **Undo** on the Dock change reverts both. A **reset** removes the setting from your configuration, so it follows its default from then on, even when the stored value already matched it.

A saved chat in History and a shared transcript show the row without either button.

## Where the tools are offered

| Where | What the chat gets |
|---|---|
| A chat of yours in the desktop app | Both tools, with cards. |
| `biorouter session` at a terminal | Both tools. A card is printed in full and answered with **Deny** or **Allow**, starting on Deny; a change to the approval mode applies to the chat from its next step. Changes to usage limits, privacy records, the dictionary and the app's window answer where to make them. |
| A `biorouter serve` page | Both tools, for the changes that need no card. A change that needs one says where to make it. |
| An editor or Jupyter AI through ACP | Cosmetic changes and tightening only (turning a capability off for new chats counts as tightening). Everything else says to change it in the Biorouter app, and each read line says which way a change can go there. |
| `biorouter run`, a scheduled run, a pipe | Neither tool. |
| A subagent, an app's chat or worker profile, a decision chat, a Crew task chat | Neither tool. |

Neither tool runs outside a chat's own turn: a direct tool call to the daemon is refused, because a card needs the turn to answer it. A Claude Code or Codex chat reaches both tools over the coding-agent bridge, with the same cards.

## Example

You can say, "Switch Biorouter to dark mode." The agent searches for "dark mode", finds the theme, and calls `settings__change` with `set` and `appearance.theme` set to `dark`. The window turns dark, and the chat shows one row for the change, with **Undo** and **Open in Settings**.

Then you can say, "Stop asking me before every tool." The agent changes the approval mode to Autonomous, which loosens a safeguard, so a card opens that says what Autonomous does and how many scheduled runs it reaches. You choose **Allow**, and this chat stops asking from its next step.

## For maintainers

- **Undo route.** The row's **Undo** posts `POST /sessions/{session_id}/settings/changes/{change_id}/undo` (`routes/settings.rs`). It asks the chat's reach, as every route that names a chat does, and the person's user-action proof, which is the approval: a reverse that needed a card applies without one, a reverse that needs the computer's sign-in still asks for it, and a reverse only the person makes in Settings is refused with its place. On a keyless `biorouter serve` page only a reverse that needs no card is accepted. The change id must be one this chat made. Two clicks on one change undo it once, in one process or across processes, under the journal's file lock. After an Undo the route adds a note to the chat ("Undone: ...") when no turn is running.
- **What windows hear.** Each change publishes a `settings` delta on the catalog feed (`GET /catalog/changes`, `CatalogChanged.settings`), which is how an open window learns that a value moved and applies a window-owned one. A delta scoped to one chat goes only to a caller that may list that chat, and a machine-wide value that identifies something, such as the microphone's device id, goes only to a caller with private standing. A withheld delta never ends a poll early.
- **The record.** Every change is a line in `<state>/settings/changes.jsonl`, with how it was approved. `history` reads this chat's lines only.

## Related documentation

- [Changing settings from a chat](../../agent-loop/changing-settings-from-a-chat.md)
- [Settings reference](../../configuration/settings-reference.md)
- [Built-in capabilities](README.md)
- [Model setup](models.md)
- [Privacy tiers](../../security/privacy-tiers.md)
- [Command reference](../../cli/command-reference.md)
