# Where a generated artifact is displayed

> **What this is.** Where each kind of artifact the agent makes is shown: a figure or a report is drawn in the answer, and an application, a web page, a file or another resource is a card that opens the side panel. The same rule holds on every surface that shows a transcript. The page also keeps the record of an older inline renderer that was removed.
> **Status:** Current. Checked against the code on 2026-12-16.
> **Audience:** contributors working on the desktop renderer.

## Inline views and artifacts

[A2UI](../extensions/built-in/auto-visualiser.md) renders validated local components in the transcript.
An inline table, chart or form is part of the answer. A tool can also return a separate HTML figure
or report. That page is drawn in the answer, in the same sandboxed frame the side panel uses, and
opens in the panel from its own button. An assistant-authored view cannot supply frame content or
bypass the artifact policy.

A plot, `render_figure` with kind `plot` ([Plot figures](../extensions/built-in/plot-figures.md)), is one
of these HTML figures and is displayed as every other figure is. Its controls move on every surface.
**Use these values**, which puts the controls' values in the composer as a draft and never sends them,
shows only in a live chat, because only a live chat's frame is told it may ask
(`__BR_VIZ_HOST_ASK__` in `components/artifacts/frameDocument.ts`).

## The rule for artifacts

Paths below are under `ui/desktop/src/`. What a tool result shows depends on what it returned:

| What the tool returned | In the answer | How it reaches the side panel |
|---|---|---|
| An HTML page that is not an application: a figure, a report, or any tool's own page | Drawn where it was made (`components/artifacts/InlineFigure.tsx`) | **Open in the side panel** in the figure's actions |
| An application (`ui://agent-drafter/<id>`) | A card | A click on the card, and by itself in the turn that built or launched it (see below) |
| A web page at an outside address | A card | Never: the card opens it in the default browser |
| Any other `ui://` resource | A card | A click on the card |
| A file a tool call wrote | A card with the file's path | A click on the card |
| A file path in the assistant's words | A link, once the panel could open it | A click on the link (see the last section) |

`inlinePages` in `a2ui/hostFigure.ts` decides which pages are drawn: every HTML source in a tool
result except an application ("An application keeps its card."). A page from a tool that is not
Biorouter's own gets the caption "From" and the extension's name (`pageMaker` in
`components/ToolCallWithResponse.tsx`). Everything else goes through
`components/MCPUIResourceRenderer.tsx`, which draws the card: a kind tile, the title and one word
for the kind (Figure, Report, Application, Page or Resource). The card only opens; it has no delete
control.

Every artifact of a chat is in one index, `buildArtifactIndex` in
`components/artifacts/artifactIndex.ts`. The transcript and the side panel read the same index
through `ArtifactChatContext.tsx`, so a figure in the answer and its tab in the panel agree on which
version is current. Keys are `fig:<id>` for a figure with an id, `app:<id>`, `file:<path>`,
`url:<address>` and `call:<tool call id>`.

### How a figure sits in the answer

The files named here are in `components/artifacts/`.

- **The same frame as the panel.** `ArtifactFrame.tsx` is the only component that writes an
  artifact iframe: a `srcdoc` document from `buildFrameDocument`, sandboxed to scripts and
  downloads. The answer passes `place="chat"` and the panel passes `place="panel"`.
- **Its ground.** A figure or a report document is transparent and stands on the ground behind it,
  in light and dark mode. A stored report that locked the other mode keeps its own ground, and a
  page with no figure runtime keeps a white ground (`frameDocument.ts`, `ArtifactFrame.tsx`).
- **Scrolling.** A plain wheel over a figure in the answer scrolls the chat. Ctrl or Cmd with the
  wheel still reaches the figure (`WHEEL_GUARD` in `frameDocument.ts`).
- **At most six live frames in a window.** The figures in view and those nearest to them hold a
  frame; the others keep their height and hold none, so nothing moves while the chat scrolls. A
  figure that only passes by for less than 120 ms is not drawn (`MAX_LIVE_FRAMES` and
  `MOUNT_AFTER_MS` in `liveFrames.ts`).
- **A tall page is cut.** A figure taller than 720 px is cut (`TALLEST_WHOLE`). A report is cut
  under its third figure and shows **Show N more figures**, which opens the rest in place; a report
  of three figures or fewer is shown whole (`REPORT_SHOWS`, `reportCut`). Any other tall page is
  cut at 560 px (`CUT_HEIGHT`) and shows **Open in the side panel**; a click anywhere on it opens
  the panel (`InlineArtifact.tsx`).
- **Earlier versions fold.** When the chat holds a newer version of a figure, the older one becomes
  one line, "An earlier version", with Show and Hide. It folds at once, except the one the keyboard
  is in, which waits until it is out of view (`InlineFigure.tsx`).
- **Its actions.** While the pointer or the keyboard is in the figure, a row offers Ask about it
  (live chat only), Copy or Copy picture, Open in the side panel, and a menu with Show data or Show
  source, Copy data, Save as SVG and Save as PNG where the figure can do them. In an answer
  narrower than 480 px, or by touch, the row is the menu alone (`ArtifactActions.tsx`).

### What opens the side panel by itself

Only an application, and only in the turn that built or launched it. The comment above
`decideArtifactAutoOpen` in `components/BaseChat.tsx` says it: "Nothing a chat makes opens the side
panel by itself, except an app it has just built or launched." The rules:

- `appsToOpen` keeps entries of kind `app` and keys each by the turn it was last worked on, so an
  application opens once for each person's message it is built or launched for, and one the
  person closed stays closed while that turn goes on changing it.
- An application counts only while the chat is live (a turn running, or one that ended less than
  15 s ago, `shouldAutoRepairArtifact`) and only from the chat's last turn.
- When several are new, the newest wins. Applications a saved chat already had are recorded when it
  loads, so opening a chat opens nothing. An application already live in the panel reloads where it
  is.

### Repair of a broken figure

When a figure's frame reports a render error, a live chat asks the agent to make it again, with
these limits (`artifactToRepair` and `handleArtifactRenderError` in `components/BaseChat.tsx`):

- only a figure from the turn the chat is in, in its current version; an earlier version reports
  nothing (`InlineArtifact.tsx` passes no error handler for it);
- once for a figure in a turn, and once for the same error text;
- only while the chat is live, as above. A turn still running gets the message when it ends.

### The surfaces that show a transcript

| Surface | Component | What differs |
|---|---|---|
| Live chat | `components/BaseChat.tsx` | Opens a new application by itself, and repairs a broken figure |
| Home | `components/Hub.tsx` | A panel with an empty index, for what the person opens there |
| Saved chat (History, and a schedule's run detail) | `components/sessions/SessionHistoryView.tsx` | `surface="replay"`, no `onRenderError` |
| Shared chat (a transcript that left the machine) | `components/sessions/SharedSessionView.tsx` | `surface="replay"`, no `onRenderError` |

One page that renders no transcript mounts the same panel: the Skills page
(`components/skills/SkillsView.tsx`), where "Show provenance" opens an item's `PROVENANCE.md` as a
file, with `surface="replay"`, and nothing opens until the person asks.

The panel's open and close state is shared by all of them (`components/artifacts/useArtifactPanel.ts`).
A saved or shared transcript draws its figures in the answer the same way, reads its index with
`useSavedArtifactChat`, and passes no `onRenderError`, so it never asks for a repair and opens
nothing until the reader clicks. A replay panel cannot type a location or open a new tab, and has no
Hide from the agent item ([The side panel's bar](preview-panel/panel-bar.md)).

Nothing else routes an artifact. The transcript used to carry a second discriminator, a tool result
whose `_meta.ui.resourceUri` named an MCP App, and **no Rust code in this repository has ever
emitted that key**. That is why removing the MCP apps feature in September 2026 could not change
what any Biorouter tool displays. The removal record is filed under
[`docs/history/`](../history/README.md).

## Why this is enforced by types, not convention

`onOpenArtifact` is a **required** prop on the whole transcript chain: `ProgressiveMessageList`,
`BioRouterMessage`, `ToolCallWithResponse`, then `InlineFigure` (and `InlineArtifact` inside it)
or `MCPUIResourceRenderer`. A surface that renders a transcript without somewhere to put an
artifact does not compile.

That is the correction for how the split arose in the first place. `MCPUIResourceRenderer` used to
infer "am I in a live chat?" from whether `onOpenArtifact` happened to be passed, and fell back to
an inline iframe when it was not. Nobody decided that saved transcripts should render figures
differently; two call sites simply omitted a prop. An optional callback made the divergence
invisible, so it survived for as long as nobody compared the two surfaces side by side.

## What an inline frame actually cost

This section and the next are a record of the inline renderer removed in August 2026 (#102). The figure
drawn in an answer today is not that renderer: it is the panel's own `ArtifactFrame`, with the same
document builder and sandbox. The removed inline path was not a lighter version of the panel. It was
a second renderer:

- **A second CSP.** The inline frame ran the figure through `/mcp-ui-proxy` under one policy while
  the panel ran it under another. When [`ARTIFACT_WRAPPER_CSP` was wrong](artifact-cdn-assets.md),
  the surfaces failed independently and had to be diagnosed independently.
- **A second action channel.** `handleUIAction` gave the guest document a way to request prompts,
  links, notifications and tool calls that the panel has no equivalent for. On a saved transcript
  the prompt bar rendered and its Send button called `append={() => {}}` — a *truthy* no-op, so the
  control looked live and did nothing. The shared-session view omitted `append` entirely and
  returned an honest `UNSUPPORTED_ACTION` for the same guest action. Two read-only surfaces, two
  different answers.
- **A second resize contract.** The inline frame set `autoResizeIframe: { height: true }` and grew
  with its content. The panel sizes the frame itself. Figures still post `ui-size-change`, which is
  now consumed only by an enclosing dashboard report.
- **A fabricated session id.** `SessionHistoryView` passed `sessionId: 'session-preview'`, a string
  belonging to no session. Everything that scopes work by id — the scroll broadcast, Branch —
  addressed a chat that does not exist. It now passes the real `session.id`.

## What was removed

- The inline branch of `MCPUIResourceRenderer` (523 lines → 83), with its proxy-URL effect, its
  five UI-action handlers, the pending-link and pending-prompt bars, and the hover expand button.
- The daemon's `/mcp-ui-proxy` route and its HTML shim, plus its exemption from the secret-key
  middleware in `crates/biorouter-server/src/auth.rs`. It had no non-desktop consumers. **The
  reasoning about opaque `null` origins in `routes/workspace.rs` survives it** — an artifact frame
  is still sandboxed without `allow-same-origin`, so it still presents `Origin: null`.
- The standalone artifact **window** (`open-artifact-window` IPC, `openArtifactInWindow`). Its only
  entry point was the inline card's expand button. "Open in browser" from the panel
  (`openArtifactInBrowser`) is a different path and stays.
- The `/mcp-ui-proxy` allowance in `isAllowedArtifactFrameNavigation`. The policy is now a closed
  set of two literals — `about:srcdoc` and `about:blank` — with nothing configurable about it, which
  is strictly tighter than what it replaced.

## What deliberately stayed

- **`@mcp-ui/client`.** The panel still mounts `UIResourceRenderer` for the `mcpResource` kind — a
  `ui://` resource that is neither HTML nor a URI list — and `ToolCallWithResponse` still uses
  `isUIResource` as a type guard.

## If you are about to add a second surface

Don't add one silently. The failure mode this page exists to prevent is not "someone writes a bad
renderer" — it is a prop quietly going missing at one call site and a whole class of user never
seeing the same thing everyone else sees. If a surface genuinely needs a different presentation,
make the choice explicit and testable at the call site, and write down why here.

## A link is only a link when the panel could open it

A file path the assistant mentions is rendered as an accent-coloured, underlined,
clickable control — but only once the main process confirms the panel could actually
show it. Until then, and whenever it could not, the same text renders as ordinary
prose: no accent, no underline, not focusable, no click handler.

"Could show it" is deliberately stricter than "the file exists". The check runs the
same allowlist and the same symlink refusal that `read-artifact-file` runs, because a
verdict reached down a *different* resolution than the click takes is worse than no
verdict — it paints an accent link onto a file the panel then refuses to open. It also
keeps the reply from being an existence oracle: a path outside the allowlist answers
"no" exactly as a deleted one does, and the reply carries two booleans and nothing else.

Four states, and the two that look alike are the design:

| state | meaning | rendering |
|---|---|---|
| `unchecked` | we know nothing — no bridge, or the check itself failed | link (legacy behaviour) |
| `checking` | asked, no answer yet | plain |
| `present` | confirmed | link |
| `missing` | asked, and it is gone or denied | plain |

`missing` is an answer; `unchecked` is the lack of one. Defaulting to plain and
*upgrading* is what stops a dead path being clickable even for one frame. Routing a
**failed** check to `unchecked` rather than `missing` is what stops one transient IPC
hiccup stripping every real file in the transcript of its link — the same bug pointed
the other way. Surfaces with no bridge at all (the vitest suites, `biorouter serve` in a
browser) keep the pre-existing behaviour of linking everything.

Path resolution is operating-system independent by construction: drive-letter and UNC
paths are recognised on every platform and refused rather than grafted onto a POSIX
working directory, `~` expands from `$HOME` / `%USERPROFILE%` with `os.homedir()` behind
it, and every join goes through `node:path`.

⚠ **jsdom cannot check the part that was reported.** The defect was a *colour*, and a
component test asserts a class without knowing whether that class resolves to anything.
`ui/desktop/.filelink-harness/` mounts the real component with the real stylesheet for
exactly that reason; run it with
`npx vite --config .filelink-harness/vite.config.mts --port 5299`.

## Related documentation

- [The side panel's bar](preview-panel/panel-bar.md): what the panel shows above each place it opens, its keys, and what a `biorouter serve` page leaves out.
- [How A2UI figures work offline](artifact-cdn-assets.md): local libraries, older saved figures and the artifact sandbox.
- [Which session the app's hooks are installed on](renderer-session-hooks.md): which of the renderer's two CSP policies actually enforces, and why the answer was "only the `<meta>`" until September 2026.
- [A2UI capability](../extensions/built-in/auto-visualiser.md): the user-facing guide to the figures themselves.
- [Plot figures](../extensions/built-in/plot-figures.md): the `plot` kind and its controls.
- [Renderer testing traps](renderer-testing-traps.md): why a frontend test can pass while the code it covers is broken.
