# The chat composer

> **What this is.** How the chat composer is laid out, what its `+` popover holds, how a chat's built-in capabilities and contexts are switched for that chat alone, and how the composer moves.
> **Status:** Current (owner direction, 2026-11-13).
> **Audience:** anyone changing `ChatInput.tsx`, the `+` popover, the footer line or the tool lists.

## One line

The composer is one card and one footer line, the same on Home, in a chat, in a split pane and in a subagent's tab (all of them render `ChatInput`).

The card holds, from the top: the message queue, any notice (no model, a usage limit, an image the model cannot read, dictation's line), the chips that go with the message, and then ONE row:

| Slot | What it is |
|---|---|
| `+` | Attach files, mention, commands, and the chat's tool lists (below). A decision chat has none. |
| The text | Grows upward with what is typed, then scrolls. |
| Microphone | Dictation, when it is available. |
| Send or Stop | Always the row's last child. |

The controls keep to the text's last line, so a long draft never moves them. The row is `.br-composer-row` in `composer/composer.css`; each control sits in a 32px slot, centred, so the 32px microphone and the other buttons share one centre line with a single line of text.

Under the card, the footer line (`bottom_menu/ComposerFooter.tsx`): the working folder on the left; the model, the context ring and the chat's cost (where its usage limit is set) on the right. On Home only the folder and the model show. The model chip opens its menu above the card, never over the draft (`ModelsBottomBar`'s `menuClearOf`). It names the model by its display name, the one name every surface uses ("Claude Haiku 5.5" for `us.anthropic.claude-haiku-5-5`, from `modelDisplayName` in `bottom_menu/modelLabel.ts`, which `bottom_menu/modelNameSurfaces.test.ts` holds every surface to); the raw id is in the chip's tooltip and in an InfoTip beside the name in its menu. The ring and the cost open footer cards: a hover peeks, a click pins ([shared controls](shared-controls.md), "Hover and click"). The folder is a control like the model chip: a hover shows its tooltip ("Working folder: ~/…" and whether a click can change it), and a click opens the folder chooser while the chat is empty, or the chat's folder access card once it has messages ([shared controls](shared-controls.md), "The folder chip").

## Context meter and compaction

The context ring shows the chat's reported token use against the selected model's context window. It appears once the app knows the window for that model. Decision chats have no ring. Hover over the ring to preview the details or click to keep the card open. The marker shows where automatic compaction is configured to start. If a token ceiling is configured, the earlier of that ceiling and the percentage threshold applies. Where the chat allows changes, drag the marker to adjust the threshold or use the card's control to turn automatic compaction off. **Compact chat** requests a manual compaction.

Compaction typically summarizes the older conversation and keeps recent turns verbatim. The original messages remain in your transcript while subsequent model requests use the compacted history. A summary can lose details, and compacting conversation history cannot reduce the space used by the system prompt or tool definitions. If enabled extensions are taking up space, the card offers **Review extensions** when the chat can call more than 60 tools.

### What the agent can manage

Eligible chats offer the agent a `context` tool. It requires the default system prompt variant and native tool calling. Guided and small-local variants, tool bridges, tool shims, client-only extension sessions and scoped Crew sessions omit it. A restricted subagent's tool list can also exclude it.

- `status` reports the context reading at the start of the tool round. It includes used tokens, the model limit, the automatic compaction trigger when enabled, and an estimate flag. The breakdown by system prompt, tools and conversation is estimated. Status also indicates when the fixed system and tool content fills the compaction budget. It can list active note IDs and eligible or already saved tool results, with omission counts for truncated lists. It returns metadata for saved results, including paths and sizes.
- `compact` requests one compaction per tool round. Optional keep-notes guide the summary toward details supported by the transcript. They carry no guarantee of verbatim preservation. The request can be declined when the fixed prompt and tools fill the compaction budget or when the chat or reply reaches its usage limit.
- `pin` creates a standalone working note. An eligible pin survives summarization verbatim while it fits the pin budget. By default that budget is at most 32 messages and an estimated quarter of the model's window. Compaction sheds older pins first and shows an inline notice when it demotes them. Demoted notes can be summarized like other older messages. `unpin` releases an active note by ID so future compaction can summarize it normally. Pinning applies to working notes, so a prior tool call or result cannot be pinned through this action.
- `drop` saves an eligible earlier tool result as text in a private local file. The agent's context gets a short reference and the original result stays in the transcript. The chat must have Developer access and a tool that can reopen the file. Results from the latest tool round and results with model-facing non-text content are ineligible. The action requires an unambiguous ID for a matching request and response.

Changes queue until the current tool batch has been saved. The tool's queued acknowledgement means the request was accepted for processing. The operation's outcome arrives separately.

## The `+` popover

`composer/ComposerPlusMenu.tsx` replaced two controls: the old `+` menu and the Tools chip. It opens one popover above the `+`, in the Tools popover's style (`.br-picker-popover`), with one list at a time and a segmented control on the bottom edge:

- **Add**: Attach files, Mention (`@`), Commands (`/`) and, in an ordinary chat, Decision models and monitors. A click on `+` always opens here.
- **Extensions**, **Skills**, **Knowledge**: the lists that used to be under the Tools chip, with their search field, scope line, bulk action and switches.

The segmented control never moves (R-25): it is the popover's last child, Radix pins a `side="top"` popover by its bottom edge, and collision handling is off, so a longer list grows the popover upward. The control's thumb slides on the spring like every segmented control. The popover is the model menu's width, 288px, from the one token both take (`--composer-popover-width`, owner 2026-11-19), and the four segments are each their label plus an equal share of the room, so every label stays whole and the gaps between them are equal ([shared controls](shared-controls.md), "Menus"). The counts the Tools chip used to carry (extensions, skills and knowledge bases on in this chat) are now the `+`'s tooltip and accessible name.

Something elsewhere in the app can open the popover straight on this chat's Extensions (`openCurrentChatExtensions`, `utils/sessionToolEvents.ts`). Its one caller is the context card on the footer: when a chat can call more than 60 tools, the card says so in one line, with the reason in an InfoTip, and offers **Review extensions** beside **Compact chat** (`alerts/toolCountWarning.ts`). The tools' definitions are part of what fills the context window that card reports, and the card already follows the hover-peeks, click-pins rule. The line used to be a composer alert, which the October 2026 composer rework removed, leaving the opener with no caller (Phase C F-11).

## Typing `/` and `@`

A `/` at the start of the text or after a space opens the command list, and an `@` opens the mention list; either list closes at the next space or line break (`checkForMentionOrSlash` in `ChatInput.tsx`). A `/` word that holds a further `/` is a path, not a command name, so `/Users/me/notes.md` at the start of a message opens no list and Enter sends it. An `@` word may hold a `/`, because a mention can name a folder. Enter on a list that shows nothing closes it and sends what was typed, as Escape and then Enter would; with rows, Enter picks the highlighted one. `ChatInput.slashPath.test.tsx` holds these rules.

## Built-in capabilities and contexts, per chat

The shipped capabilities (Developer, Biorouter Copilot, Web & Documents, A2UI, Memory, Knowledge, Application Drafter and the other defaults in Settings → Advanced → New chats start with and its linked pages) and the shipped Contexts (Word, PowerPoint, Excel, PDF, Biorouter overview, Multiplex, the Develop Biorouter guides, Knowledge) follow Settings for every new chat. Each one can also be switched for one chat:

- The Extensions list ends with a folded **Built-in capabilities** group. A switch there adds or removes that capability for this chat only, through the same per-chat path as an installed extension, and the change is saved with the chat.
- The Skills list ends with a folded **Built-in contexts** group. A switch there writes the chat's own skill override (`workspace_skills/v1`).
- [Multiplex](../agent-loop/multiplex.md) has the same switch a second time, under **Effort** in the model menu, and the chip names it while it is on. It starts off, unless Settings has it on. On Home it holds for the chat you are about to start, and does not change the default for new chats.

Both groups are collapsed by default (owner, 2026-11-13), so the lists show only what the person added. A group opens on a click, or while a search matches one of its rows, and folds again every time the popover closes (`useBuiltInDisclosure` in `bottom_menu/PickerPanel.tsx`, pinned by `PickerPanel.test.tsx`).

Two capabilities have no per-chat switch, because the daemon would undo it: Workspace Control (in Completely Autonomous mode the agent re-adds a delegation copy every turn) and Crew (a `/crew` grant or a Crew task supplies its tools, and only Revoke ends that). A capability or Context with nothing to switch reads "Not available in this app".

Per chat beats Settings in both directions: a chat can turn on a Context that Settings has off, and turn off one that Settings has on (`compose_state` in `crates/biorouter/src/agents/skill_catalog.rs`).

The model sees a switch at once. The system prompt's skill list is rebuilt every turn, but the conversation above it may still say a skill is loadable, so the skills extension also writes this chat's own switches into the per-request block (`get_moim` in `skills_extension.rs`, anchored by `agents/moim.rs`): a new block is appended at the end of the conversation only when its content changes, so a mid-chat switch is the newest thing the model reads, and a chat that follows Settings adds nothing (Phase C F-11).

A subagent the chat starts inherits both: the chat's capabilities as they are, and a copy of its Context choices on the subagent's own chat, so the subagent's `+` popover shows them. The chat's agent can change either for one subagent; see [Subagents](../agent-loop/subagents.md#extension-control). On Home, where there is no chat yet, a capability switch shapes the next chat and a Context switch is the Settings switch itself. Built-ins never join Enable all or Disable all, and they are not counted in the `+`'s tooltip.

## Motion

All of it is transform and opacity on the motion tokens (`styles/motion.ts`), and none of it plays under reduced motion.

| Moment | What moves |
|---|---|
| Empty to written | Send turns accent and its arrow settles in on the spring (`data-armed`). |
| Sending | The sent text lifts 8px and fades from where it was typed (`composer/useSendMotion.ts`), and Send's arrow leaves upward and returns. The field empties at once. |
| `+` open | The glyph turns 45 degrees on the spring, so the same button reads as close. |
| Switching lists | The segmented control's thumb slides on the spring. |

## Related documentation

- [Shared controls](shared-controls.md): the hover and click rule, footer cards, menu triggers.
- [Decision models](decision-models.md): what a decision chat's composer leaves out.
- [Skill catalog](../extensions/skill-catalog.md): the one composition rule for skills and Contexts.
- [Dictation surfaces](../dictation/surfaces.md): the microphone beside Send.
- [Subagents](../agent-loop/subagents.md): what a subagent inherits from the chat's per-chat switches.
