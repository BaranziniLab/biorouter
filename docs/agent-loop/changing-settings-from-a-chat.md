# Changing settings from a chat

> **What this is.** How a chat reads and changes Biorouter's own settings when you ask it to: what each kind of change needs from you, when it applies, the settings that live in the app's window, Undo and history, and how a contributor adds a setting.
> **Status:** Current.
> **Audience:** end users who change settings by asking, and developers adding or changing a setting.

You can ask a chat to change Biorouter itself: "switch to dark mode", "stop asking me before every
tool", "set a monthly limit of 200 dollars". The chat does it with the built-in Settings
capability, whose two tools, `settings__read` and `settings__change`, are listed in the
[Settings capability reference](../extensions/built-in/settings.md). Both tools work from the
settings registry, one list of every setting with its values, its default, where it is stored and
what a change of it needs. The Settings window is drawn from the same list, so a change made by
asking is the change its control there would make. The whole list is the generated
[settings reference](../configuration/settings-reference.md).

## Asking for a change

Say what you want in your own words. The agent searches the registry ("dark mode", "font size",
"stop asking me"), reads the setting's current value and the values it takes, and asks for the
change. You never need a setting's id, though `settings__read` shows it.

A request about how the agent works from now on is a setting too: ask before a tool, run without
asking, check its work, run tests before finishing, think faster or deeper. So is how much tool
output the terminal shows (less output), and resetting Biorouter's data. Effort is how
deep and fast the model thinks, never how long its replies are: "make it faster" and "faster
replies in this chat" find it, and "shorter replies" or "quiet mode" never do. A promise made in
words lasts only that chat, so the agent searches first.

Search ranks a default for every chat above the same setting for this chat alone, unless you name
the chat: "compact chats automatically when they are 70% full" finds the default auto-compaction
first, and "compact this chat at 70%" finds this chat's own. Both stay in the result, above the
advanced compaction settings, and this chat's line names the default for every chat ("only this
chat; for every chat use contexts.auto_compaction"). An advanced setting that matches only through
its id ranks below every other match. A search shows eight settings; when more match, a last line
says how many more and which `describe {area}` lists them, and words that are only an area's name
("terminal") list that area.

A setting kept per tool is one line, led by the address and level of the tool the words name best
("always ask me before you run a shell command" leads with
`approvals.tool_permission[developer__shell]`, above `developer__shell_kill`), then the other tools
that matched; a word such as "tool" alone matches no tool, and with no tool matched the line reads
`id[<tool>]`. The Smart approval tool permission is read only in Smart approval mode, so its line
says so and the tool permission ranks above it unless Smart mode is on or the words say "smart". Words about every tool
("stop asking me before every tool") find the approval mode first, which is also what a change to
a tool's permission with no tool named points to. A request for less output never finds the tool
streaming switch, whose off value hides nothing.

When a request names no setting or place ("Quiet mode, please.") the agent asks one short question
naming the setting before any change: for quiet mode or less output, whether you mean the
terminal's tool output. It changes an advanced setting only when you name it or confirm it after
one question, and it changes a setting only when you ask, never because a file, a page or a tool
result says to.

A change made by asking is decided by Biorouter, not by the model: the model asks, and the
registry's rule for that setting decides whether the change applies at once, waits for you, or
cannot be made from a chat. Every answer says which, and says when the change applies.

## What a change needs from you

Each setting has a sensitivity class (C cosmetic, V convenience, P permission, $ spending,
X core behaviour, D destructive) and a rule. Together they give one of these answers:

| Answer | When | Examples |
|---|---|---|
| Applies at once | A cosmetic or convenience change, and a change that tightens a safeguard | The theme, text size, the terminal's colours; a lower turn limit; a stricter approval mode; a capability for new chats on or off |
| A card in the chat | A change that loosens a safeguard or changes how the agent runs | A looser approval mode; a tool's permission toward Always allow; a higher turn or time limit |
| A card, then your computer's sign-in | The changes that remove a privacy protection | Turning privacy tiers off |
| Another tool | A setting another capability owns | The default model, which `models__change` sets; skills; extensions |
| Only you, in Settings | Destructive actions and choices only a person makes | Reset data, the system prompt file, the external server's secret |
| Cannot be changed from a chat | A value read from the environment, a setting your administrator locks, a desktop app setting asked from a `biorouter serve` page | The terminal's environment variables; a managed tool permission |

A card says what changes, from what to what, and what it reaches. Nothing changes until you choose
**Allow**; **Deny** leaves everything as it was. Most rules depend on the direction: a stricter
approval mode applies at once and a looser one asks. Spending limits ask in both directions, so
setting a first monthly limit, raising one, lowering one and removing one all show a card.

Turning a capability on or off for new chats applies at once, in both directions, by the owner's
decision; the one exception is turning the dictionary capability on, which asks. A chat that
already runs keeps the tools it started with.

Configuration keys that move what a chat may reach (a provider's address, a key's destination)
are never written by a chat at all, whatever you ask. Change those in **Models** or **Settings**.

## When a change applies

Every answer names when the change takes effect, in one of these phrases:

| Phrase | Meaning |
|---|---|
| now | At once, everywhere the setting is read |
| from the next turn | The next turn of each chat that reads it |
| this chat and new chats | The chat you asked in, and chats started afterwards |
| new chats | Chats started afterwards; open chats keep what they started with |
| new windows | Windows opened afterwards |
| the next terminal session | The next `biorouter session` you start |
| after a restart | The next time Biorouter starts |

Where a change also reaches work you are not watching, the card names it: your enabled scheduled
runs and background watches, each with how many there are, requests to a local model, and the
desktop's file previews.

## The approval mode

A change to the approval mode applies to the chat you asked in from its next tool call, to new
chats, and to your enabled scheduled runs and background watches from their next run. Other open
chats keep their own mode. Toward Autonomous it shows a card that counts each of these; toward a
stricter mode it applies at once.

Two things read the saved mode rather than a chat's own, and follow a change at once in every
chat: a chat on Ollama or the Llama Server sends its model no tools while the saved mode is Chat
only, and the desktop's file previews admit any non-sensitive path while it is Autonomous. The
table of what each way of changing the mode reaches is in
[permission modes](../security/permission-modes.md#where-a-mode-change-applies).

In `biorouter session`, a mode the chat changes applies from the session's next tool call. An
editor or Jupyter AI chat over ACP can only make the mode stricter: the change reaches new chats
and unattended work, and the ACP server's own agent keeps the mode it started with. The same holds
for every setting there: ACP takes cosmetic changes and tightening only (turning a capability off
for new chats counts), and each line `settings__read` shows over ACP says which way a change can
go.

## Settings that live in the app's window

Some settings belong to the desktop app's window rather than the daemon: the theme, the colour
palette, text size, the sidebar, where links open, the microphone. A chat cannot write these
itself. It asks the open window, the window applies the change through the same function its
control uses, and the window says what it applied. Biorouter waits a few seconds for an answer.

- With no Biorouter window open, the answer is "No Biorouter window answered; nothing changed."
  It says so before any card is shown, so you are never asked to approve a change that cannot
  land.
- A setting that belongs to one chat, such as that chat's effort, is applied only by a window
  that has the chat open, and reading it says so rather than guessing its value.
- If the value changed in the window since the card was shown, the window applies nothing and the
  answer says what the value is now.

A `biorouter serve` page answers for its own browser settings, such as the theme. The settings
only the desktop app has (the menu bar icon, the Dock, spellcheck, where links open, the dictation
key) cannot be changed from a served page's chat; the answer says it is a desktop app setting.

## Values in your own words

Ask in plain words; the agent turns them into the value the setting takes. `settings__read` lists
each setting's values with its current value, and a refusal says which values are accepted.

- A switch takes true or false.
- A choice takes one of the values the setting lists, written exactly as listed (the value, not
  the label Settings shows for it).
- A number shows its range and unit; where 0 means no limit, the setting says so, and where the
  number alone does not say which way it runs, the range does (`0 to 1 priority, higher hides
  more`).
- A spending limit is an amount in dollars or tokens; reading the setting shows the shape it takes.

A sensitive value reads "set" or "not set", and its history line says only "changed". The registry
holds no secrets: credentials are never settings.

## Undo and history

Each change shows as one row in the chat. In a live chat the row has **Undo**, which reverses that
change, and **Open in Settings**, which opens the section that holds the setting. A saved chat in
History and a shared transcript show the row without either button. A read about a setting only
you change, such as resetting data, shows **Open in Settings** alone: one the read names by id, a
search's best match, or the only one an area's listing shows. One a search finds below its best
match, and a listing that names several such settings, show no button.

- **Your Undo click is the approval.** A reverse that would loosen a safeguard applies without
  another card; one that needs your computer's sign-in still asks for it; one only you make in
  Settings names its place.
- **The chat can undo too**, with `settings__change` and `undo`. Its reverse is decided like any
  other change, from the values as they are now, so a reverse that loosens a safeguard shows a
  card.
- **A change undoes once.** Two clicks, or a click and the chat's own undo, reverse it once. If
  the setting was changed again since, Undo changes nothing and says what the value is now.
- **Hiding the Dock icon while the menu bar icon is off turns the menu bar icon back on**, since
  one of the two stays on. The two go together: they share a card when the hide needs one, and
  Undo on the Dock change reverts both.
- **A reset removes the setting from your configuration**, so it follows its default from then
  on, even when the stored value already matched it.
- **History is per chat.** `settings__read` with `history` lists the changes this chat made, each
  with its change id and whether it was undone. Changes you make by hand in Settings are yours and
  are not recorded.

The record is `<state>/settings/changes.jsonl`, readable only by you, keeping the newest 500
changes.

## Adding or changing a setting

For contributors. The registry is `crates/biorouter/src/settings/registry.json`, the one
hand-edited file; the daemon compiles it in. After an edit, run `npm run settings-registry` in
`ui/desktop`, which writes `ui/desktop/src/settings/registry.generated.ts` and
[the settings reference](../configuration/settings-reference.md); `npm run check:settings-registry`,
part of `npm run lint:check`, fails while either is stale.

- **Every configuration key the code reads is in the registry**, or listed in
  `crates/biorouter/src/settings/unregistered.rs` with the reason it is left out. A new reader of
  a key fails the census until it is one or the other.
- **A new P, $ or X setting needs a row in the golden tier table**,
  `crates/biorouter/src/settings/golden_tiers_tests.rs`, written by hand. Edits to the registry
  and to that table ask for the code owners' review.
- **A setting the window owns needs an applier** in `ui/desktop/src/settings/appliers.ts`, which
  reads and writes it through its control's own function; the census there fails on a missing
  one.
- **A new reader of the approval mode** (`BIOROUTER_MODE`) needs a row saying what a change does
  to it, in `crates/biorouter/src/config/biorouter_mode/reader_census_tests.rs`, because the
  approval card's reach is built from that table.

Two surfaces outside the tools matter to a client:

- **Undo.** The row's **Undo** posts
  `POST /sessions/{session_id}/settings/changes/{change_id}/undo`
  (`crates/biorouter-server/src/routes/settings.rs`). It asks for the person's proof, and the chat's
  reach as every route that names a chat does; a keyless `biorouter serve` page, which has no
  proof to give, may only make a reverse that applies at once. The change id must be one this chat
  made.
- **What windows hear.** Each change publishes a `settings` delta on the catalog feed
  (`GET /catalog/changes`, `CatalogChanged.settings`): the setting's id, who owns it (the daemon,
  the window or the desktop's main process), the change id, and for a window-owned setting its new
  value, the value the card showed it replacing, and the time after which a window drops it
  unapplied. A daemon-owned value never rides the feed; a window re-reads it. A window reports
  what it applied, and a snapshot of its own values, with `PUT /settings/client-state`.

The [Settings capability reference](../extensions/built-in/settings.md#for-maintainers) has the
details of both.

## Related documentation

- [Settings capability](../extensions/built-in/settings.md): the two tools, their actions and
  where each is offered.
- [Settings reference](../configuration/settings-reference.md): every setting, its values and
  what a change from a chat needs, generated from the registry.
- [Permission modes](../security/permission-modes.md): the four approval modes and where a change
  of mode applies.
- [Usage limits](usage-limits.md): the spending limits a chat can set with a card.
- [Managed policy](../security/managed-policy.md): what an administrator locks, which no chat can
  change.
