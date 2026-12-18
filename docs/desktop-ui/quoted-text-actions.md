# Quote selected text into a conversation

> **What this is.** How a reader turns selected text in a chat message or a
> document, code or HTML preview into a removable, source-labelled quotation on
> that conversation's composer, and what the feature deliberately does not do.
> **Status:** Current.
> **Audience:** Anyone working on the composer, the preview panel or the quote
> wire format.

Select text in your own message or an agent reply and right-click. **Ask about it** attaches a removable quotation with its source and focuses the composer in that chat. **Copy** copies the selection. Neither action sends a message. Draft text, attachments, references and queued messages stay intact.

With nothing selected, a right click selects what is under the pointer first and opens the same menu on it, on every system: the word, the whole of a link or a button, a table's cell (beside its words too), or a block of code from the line above it. A cell that holds one value, such as `n.s.`, `<0.001`, `0.4 ± 0.1` or `—`, is taken whole with its symbols. In a longer cell, as in any other text, it is the word under the pointer. A symbol with no word beside it opens nothing. Right-click a picture in an answer, a tool's output or a document to ask about the picture or copy it. Empty space opens nothing. The same holds in a saved or shared conversation and in the side panel's previews. The system's own menu opens only in a text field, for its spelling.

**Shift+F10**, or the Menu key on a keyboard that has one, opens the menu on the selected text. With nothing selected it opens on the row, link or block of code that has the keyboard focus.

For a message you wrote, select the visible words between attachments or reference chips. Choose **Show more** to select text below the fold. You can ask while a reply is streaming. Read-only transcripts offer **Copy** alone.

In a new or existing chat, choose **+ → Quote from a file…** to preview a UTF-8 `.txt`, `.md`, `.log`, `.csv` or `.tsv` file up to 1 MiB on this device. Select a passage, choose **Ask about it**, and review the removable quotation in the composer. The file stays local. Only the selected text and its source label join your message when you send it. For a sorted local table, the label identifies the sort by column number and direction so unselected column names stay private.

In Markdown tables and CSV or TSV previews, select text within a single sorted table. **Ask about it** adds the sort column and direction to the quotation’s source label. **Copy** still copies only the selected text.

You can also ask from a [plot or table](../extensions/built-in/auto-visualiser.md). Right-click a cell, point or caption, or press and hold it with a touch screen or pen. Choose **Ask about it** to review the selected value and relevant details such as the current sort order or zoom. Changing the view alone stays local. Edit the question, then choose **Add to draft** or **Send**. If a reply is still streaming, the composer can queue the question. If the composer already contains work or needs your attention, review the draft there before sending. Read-only copies offer **Copy** alone.

For Word, Markdown, plain text, source code and rendered HTML, **Ask about it** in the preview controls attaches a selection even before the first message in that tab. Canvas-only PDFs and live external browser views do not expose text selection here.

In a saved HTML chart, select a caption or right-click a point with a visible tooltip. The menu shows the text reported by the preview. Check it before you copy or attach it. **Copy** uses that text alone. **Ask about it** adds a removable quotation labelled with the artifact and the preview zoom. The chart can misreport a selection, so the app displays the full quotation before sending. A report from an embedded document cannot directly copy text, change a draft, authorize an action or send a message.

The menu supports ordinary text, Chart.js tooltip lines and a single visible SVG tooltip in the supported preview and dashboard layouts. If a saved document has an unusual loading sequence or the chart does not expose a tooltip, select its caption or data table and use the preview toolbar.

Quotes preserve the original selected text and source locator/revision when available. The composer accepts at most 16,000 UTF-16 code units per quotation and explains oversized selections instead of truncating them. Quotes remain editable as removable chips after tab-switch draft restoration and queue editing. Existing-chat drafts are owned by both tab and session, retained in renderer memory while that tab remains open, and discarded on close or reload; no unsent text is newly persisted to disk. In split layouts, the originating chat group determines the composer; ambiguous destinations fail visibly.

The wire format uses a JSON-escaped `biorouter-quote` envelope. Validated quotation blocks are excluded from deterministic resource-reference extraction, so examples such as `/ext:developer`, `/skill(example)` and `kb_id:fixture` remain source data. Explicit resource references outside a quote still work normally.

The sidebar's chat list now offers **Delete chat…** with a permanent-deletion confirmation. It shares History’s authorized API request, cache removal and open-tab notification. **Copy chat ID** uses a native write-only clipboard bridge restricted to registered app main frames; embedded frames retain no clipboard access.

On a Mac, Chromium selects the word under the pointer only after the page has had its `contextmenu` event, so `readPointed` (`utils/pointedText.ts`) selects it first and `TranscriptSelectionMenu` and `QuotedTextSelection` open on it. A previewed page does the same inside its frame (`utils/previewInteraction.ts`). Where nothing opens, the page still cancels the event, and `opensSystemMenu` (`utils/nativeContextMenu.ts`) keeps a click that a frame lets through from the system's menu. `components/transcriptSelection.browser.test.tsx` presses the real right button on each kind of content.

## Related documentation

- [Artifact display surfaces](artifact-display-surfaces.md) — the preview panel a
  quote can be taken from, and why an artifact is shown in exactly one place.
- [Launching the dev GUI from a shell without a TTY](launching-the-dev-gui.md) —
  how to get the app in front of you to exercise any of this.
