# The side panel's bar

> **What this is.** What the side panel shows above each place it opens, and how it answers the keyboard: the bar's controls for each kind of place and the order they fold in, the start page of an empty tab, dropping files, keys and where the cursor goes, selecting an area, zoom, the files tree and the folder listing with their limits, the question asked before the agent reads a website, and what a `biorouter serve` page leaves out.
> **Status:** Current. Written from the code on 2026-12-16; each rule names the file it comes from.
> **Audience:** contributors changing the panel, and anyone checking what it should do.

Paths are under `ui/desktop/src/components/artifacts/` unless they say otherwise. Where a figure
or a report sits in the answer, and what opens the panel by itself, is in
[Where a generated artifact is displayed](../artifact-display-surfaces.md).

## The bar

Every tab has one bar above its content (`panel/PanelBar.tsx`). The content says what the bar holds,
as data: a view switch, a Copy, and the items of the `⋯` menu (`panel/barSpec.tsx`). A tab that is
fading out after a switch puts nothing in the bar (`BarSpecGate`).

From left to right:

1. **Show files** or **Hide files**, where the files tree can open (see [Files](#files)).
2. **Back** and **Forward**, for a file, a folder, a website, or a tab that has held more than one
   place. Each is disabled when there is nowhere to go (`hasHistory` in `ArtifactViewer.tsx`).
3. **Reload**, for a file, a figure the chat still holds, and a website that was opened. While a
   page loads it is **Stop loading**, in the same place, so a press on Stop never lands on Reload
   (`hasReload`).
4. **The location.** At rest it is plain text: a file or a folder as the folder names down to it, a
   website as its host and path. A figure, an application and the decisions show nothing there,
   because the tab above names them (`LocationText` kind `named` in `panel/LocationField.tsx`). A
   link the person has not opened yet shows its address only in the bar, and nothing is loaded
   (`OpenHere` in `web/WebPageView.tsx`). A click, Enter or Cmd+L (Ctrl+L) turns it into a field
   with the whole path or address selected. In a saved or shared chat it can only be read.
5. **Update**, when a file or an application changed but the new version is held back (see
   [Live updates](#live-updates)).
6. **The view switch**, for a kind that can be read two ways.
7. **Copy.** For a moment after a press its icon is a check, or a warning when nothing was copied,
   with the hint "Biorouter could not write to the clipboard. Select the text and copy it with your
   keyboard." (`COPY_OUTCOME_MS` is 1600 ms).
8. **Select an area** (see [Select an area](#select-an-area)).
9. **`⋯` More actions.**

Items 5 to 9 hide while the location is being edited.

The `⋯` menu holds, in separated groups: the folded view switch; a folded Copy and a folded or
unavailable Select an area; the content's own items; and **Hide from the agent** or **Show to the
agent**, which only a live chat's tab that is not empty has. Each item carries a letter that runs it
while the menu is open (`shortcuts/menuKeys.ts`), for example C for Copy, L for Copy address, G for
Select an area and H for Hide from the agent.

### What folds when the bar is narrow

The location keeps at least 150 px. What does not fit goes into `⋯`, always in this order: first
Select an area, then the view switch, then Copy. `⋯` and Update never fold (`panel/barFit.ts`).
The widths are measured at the Small text size. At Standard and Large the buttons are 30 and 32 px
wide and the location gives way, so a 360 px panel holds the same buttons at every text size, with
a location of 152, 137 or 120 px.

### Controls for each kind

The file items are **Open in its default app** (files only), **Reveal in Finder** (**Show in
folder** on Windows and Linux) and **Copy path** (`fileActions` in `viewers/viewerBar.tsx`). A
`biorouter serve` page, and a file that is not there, get only Copy path.

| Kind | View switch | Copy | `⋯` |
|---|---|---|---|
| Code and plain text | none | Copy text | the file items |
| Markdown, HTML file | Preview, Raw | Copy text | the file items; an HTML file in Preview adds Zoom out, Actual size, Zoom in |
| CSV and TSV | Table, Raw | Copy text | the file items |
| Notebook (`.ipynb`) | Preview, Raw | Copy text | the file items |
| Image | Fit, 1:1 | Copy picture | the file items, and Ask about the picture in a live chat |
| PDF, Word, PowerPoint | none | none | the file items, Zoom out, Fit width, Zoom in |
| Spreadsheet | none | none | the file items, Zoom out, Actual size, Zoom in |
| Folder, a file that cannot be read, a file that cannot be previewed | none | none | the file items |
| Figure or report | none | Copy picture or Copy text | Open in browser (desktop only), Zoom out, Actual size, Zoom in |
| Website | none | Copy address | Open in default browser, Find in page, Zoom out, Actual size, Zoom in, Add bookmark or Remove bookmark, Show downloads, Import from Chrome…, Clear this site's data |
| Application | none | none | Open in browser; while a field in it has the keyboard, Dictate into this application, and Include my private terms where private terms may be used |
| A link not opened yet | none | Copy address | Open in default browser |

Sources: `viewers/TextFile.tsx`, `NotebookPreview.tsx`, `viewers/ImageFile.tsx`,
`DocumentPreview.tsx`, `viewers/PreviewBody.tsx`, `viewers/ArtifactBody.tsx` and
`web/useWebPage.tsx`. On a website, Import from Chrome… is offered only on a page the person opened,
and only when an import is available (`mayImport`). Clear this site's data reloads the page once
the data is cleared. A file that cannot be read offers **Choose it…**, which opens the system's own
window, because choosing a file there is what grants it.

## The start page

A new tab is empty and shows the start page (`panel/StartPage.tsx`). Its one field is the location
in the bar, and an empty tab always shows that field. Its placeholder is "Type a web address or a
path"; after **Open a website** it is "Type a web address, or words to search for".

The page offers:

- **Open a file…** and **Open a folder…**, which open the system's chooser (desktop only);
- **Open a website** (desktop only);
- the chat's working folder, by name, with its path under it (desktop only);
- **Decisions in this chat**, in a chat;
- **Bookmarks**, after Open a website, before anything is typed (desktop only);
- **From this chat**: what the chat made or named, 8 rows before Show all (`CHAT_ROWS`); a file the
  assistant only named is listed once it is found on disk;
- **Pages you visited**, 5 rows from the browser's history as the person types (`VISITED_ROWS`,
  desktop only);
- the note "Or drop a file, a folder or a link here" (desktop only).

The arrow keys move through the rows and Enter opens the highlighted one. Cmd+Enter (Ctrl+Enter), a
Cmd or Ctrl click, or a middle click opens it in a new tab. Typed text that names nothing gets
"Biorouter could not open that. Check it and try again." (`panel/useLocationField.ts`).

In the field: Enter with the place unchanged reloads it, Cmd+Enter (Ctrl+Enter) opens a new tab,
Escape leaves the edit (an empty tab keeps its field), and leaving the field leaves the edit. A
website tab that goes to another address keeps its page history.

## Dropping files

A file, a folder or a link dropped anywhere on the panel opens in it (`panel/usePanelDrop.ts`):

- at most 10 files from one drop;
- the first fills an empty tab in front, and the rest open in new tabs;
- a link opens only when no file is dropped with it, and only its first `http` or `https` address;
- the main process grants each dropped file. One it cannot open gives "Could not open" and the
  file's name, with "Try again.";
- while something is dragged over the window, a layer reading "Drop to open here" covers the panel,
  because a figure's frame would otherwise take the drop.

Dropping works only in a live chat's open panel on the desktop.

## Keys and where the cursor goes

The panel listens for no key of its own except Escape. The app's menu and its one key listener ask
the panel first while the keyboard is in it (`panel/panelShortcuts.ts`, `shortcuts/useAppCommands.ts`).
With the keyboard anywhere else these keys belong to the chat or the page. In a split, each pane has
its own panel, and the keys act on the panel that holds the keyboard (`runPanelCommand`).

| Key (macOS; Windows and Linux) | In the panel |
|---|---|
| Ctrl+Tab, Ctrl+Shift+Tab; also Cmd+Shift+] and Cmd+Shift+[ (Ctrl+PageDown and Ctrl+PageUp) | Next and previous tab |
| Cmd+1 to Cmd+8 (Ctrl+1 to Ctrl+8), Cmd+9 (Ctrl+9) | That tab, the last tab |
| Cmd+[ and Cmd+] or Cmd+Left and Cmd+Right (Alt+Left and Alt+Right) | Back and Forward |
| Cmd+L (Ctrl+L) | Edit the location; where it can only be read, the message box instead |
| Cmd+W (Ctrl+W) | Close the tab in front |
| Escape | Fold a files tree that lies over the content |
| Cmd+Option+B (Ctrl+Shift+B), anywhere | Show or hide the side panel |

The chords come from `shortcuts/registry.ts` (`tab.next`, `tab.previous`, `tab.1` to `tab.8`,
`tab.last`, `go.back`, `go.forward`, `composer.focus`, `panel.toggle`). Cmd+W closes a panel tab
only while the keyboard is inside the open panel; anywhere else it closes the chat's tab
(`panel/panelToggleRegistry.ts`). The full list is in [Keyboard shortcuts](../keyboard-shortcuts.md).

Where the cursor goes (`panel/panelFocus.ts`):

- A person who opens the panel, or a new tab, gets the field of an empty tab, or else the tab in
  front.
- Something opened from the chat leaves the cursor in the chat.
- When the control the cursor was on goes away inside the panel, it moves to the location, or to
  the tab in front.
- Hiding the panel, or closing its last tab, gives the cursor to the side panel button in the header
  (`panel/PanelHeaderButton.tsx`).

## Select an area

**Select an area** draws a rectangle over what the tab shows; its menu then offers **Ask about it**
(in a chat) and **Copy** (`panel/useAreaSelection.tsx`, `AnnotationOverlay.tsx`). Neither sends
anything: Ask about it attaches a picture of the area to the chat's message box
(`utils/annotationChannel.ts`), and Copy puts it on the clipboard. On a website the rectangle is
drawn over a still picture of the page.

With the pointer: drag. Shift keeps a square, Option sizes from the center, and holding Space moves
the rectangle while dragging.

With the keyboard ("Drag, or use the arrow keys · Esc to cancel"):

- the first arrow key draws a rectangle in the middle, half the size of the area;
- the arrows move it 8 px at a time;
- Shift with an arrow sizes it, 8 px at a time;
- Enter chooses it; Esc cancels.

A second press of the button also cancels. While an area is being selected, a changed file waits
(see [Live updates](#live-updates)). Select an area is offered only in a live chat, and not on an
empty tab, the decisions, an error, a file that cannot be previewed, or a link not opened yet
(`canSelectArea` in `ArtifactViewer.tsx`).

## Document zoom

PDF, Word and PowerPoint pages are drawn at the panel's width, which is their 100%. Zoom out, Fit
width and Zoom in are in `⋯`, from 50 to 400% in steps of 25 (`viewers/useDocumentZoom.ts`,
`viewers/useFrameZoom.ts`). A page wider than the panel scrolls sideways. While the document itself
has the keyboard, the keys `+` (or `=`), `-` and `0` zoom in, zoom out and fit the width
(`zoomKeys` in `viewers/ZoomPill.tsx`). While it is zoomed, a small control in its corner shows the
zoom, with Zoom out and Zoom in buttons beside it.

A figure, a report, an HTML file and a spreadsheet zoom over the same range, and their reset is
Actual size. A website's zoom is the browser's own.

## Files

### The tree

**Show files** opens a tree of the folder beside a file or a folder (`files/useTreePane.tsx`,
`files/FileTree.tsx`):

- In a body 520 px wide or more it is a column beside the content, 180 to 420 px wide (220 at
  first) and leaving the content at least 300 px. There it opens by itself for a folder and stays
  folded for a file, until the person chooses. Narrower, it lies over the content, only while the
  person shows it. Its edge moves 16 px at a time with the arrow keys, Home and End go to its
  limits, and a double click sets it back to 220 px (`files/treeFit.ts`).
- Its root is the folder it already shows while the file is inside it; else the folder shown; else
  the chat's working folder when it holds the file; else the file's own folder.
- Over the content, Escape clears the filter first, then folds the tree.
- Keys: the arrows, Home, End, Right and Left to open, fold or go to the parent, and typing a name
  to jump to it. Enter opens the entry. Cmd+Enter (Ctrl+Enter), a Cmd or Ctrl click, or a middle
  click opens it in a new tab. A double click lifts what the first click opened into a new tab.
- The filter reads the whole folder once, up to 10,000 files (`TREE_READ_LIMIT`); a longer folder
  shows "The first 10,000 files". Dot files are hidden, and the filter does not find them.
- In a git repository it shows the branch and a status for each entry: Untracked, Modified,
  Staged, Committed or Pushed.
- A folder that cannot be read says "This folder can't be opened.", and a row says "can't be
  opened". An empty folder says "This folder is empty."; a filter that finds nothing says "No
  matching files".

### The folder listing

A folder's tab lists it (`files/FolderListing.tsx`): folders first, then by name, with each entry's
size and when it changed, and the folder's README under the list. It shows 200 rows before Show all
(`LISTING_ROWS`). The main process lists at most 5,000 entries (`MAX_PANEL_FOLDER_ENTRIES` in
`utils/panelFolder.ts`), and a cut listing says "The first N files". Names that start with a dot,
and anything that is not a file or a folder, are left out (`utils/artifactDirectory.ts`). The
arrows, Home and End move through it, and Cmd+Enter (Ctrl+Enter) opens a row in a new tab.

### Live updates

The files and folders a window's panel shows are watched by the main process
(`utils/panelWatcher.ts`):

- A changed file is drawn again in place. Only a form the person typed in, or an area being
  selected, holds the new version back; the bar then shows **Update** with the hint "The file
  changed" (`panel/usePanelContent.ts`).
- If reading the new version fails, the last one stays and the button reads **Retry update**: "Could
  not read the update. The previous version is still shown."
- An application that is rebuilt while it is idle reloads by itself; otherwise the bar shows Update
  with "The application changed".
- A window asks for at most 128 watched paths, files first. Past 64 watched folders in a window, 256
  in the app or 32 listed folders in a window, the rest are checked every 2 s instead.
- The home folder itself, a volume root, the system temporary folder, anything under `/Volumes`, a
  network path, and any folder whose watch failed are also checked every 2 s.
- Changes inside `.git`, and changes to dot files in a listed folder, are ignored.
- A hidden window watches nothing. When it shows again, or gains focus, it checks once for what
  changed.

## Websites and the agent

A website opens in the Biorouter Browser inside the panel ([The built-in browser](../built-in-browser.md)).
Whether the agent may read a page is decided in the main process (`decideAgentUse` in
`utils/embeddedBrowser.ts`):

- A tab the person hid with **Hide from the agent** is never read.
- A closed panel is not read, except the pages the agent opened itself (`bindingFor` in
  `web/pageHost.ts`).
- With a private model, the agent may read the page.
- With a public model, a local page is not read, and neither is an application whose own model may
  be private (one that does not say counts as private). A site the person declined is not read. A
  site the person has not answered for is asked about, unless the agent opened the tab.

The question is one row above the page: "Let the agent read" and the site's name, or "Let the
agent read this application?", with **Allow** and **Hide** (`web/PageNotices.tsx`). Hide declines
and also hides the tab from the agent. It is asked once for each site in each chat, and only while
the chat's model is public (`useAgentModel`). A site is its host without `www.`.

- The answers live in memory only, are never written to disk, and are cleared when the app quits
  (`SiteAnswerBook`).
- Each answer belongs to the provider the row named. When the chat moves to another provider, or to
  a private model, its answers are dropped, so moving away and back asks again (`noteFrame`,
  `movedTo`).
- Showing a declined website's tab to the agent again, with a public model, answers yes for that
  site (`hideTab` in `ArtifactViewer.tsx`).
- A tab the agent opened becomes the person's when the person types in its page, uses Back or
  Forward there, or clicks a link that goes to another site. From then on its sites are asked
  about like any of the person's tabs (`takenOver` in `utils/embeddedBrowser.ts` and
  `web/pageHost.ts`).
- **Ask about it** from Select an area on a website sends nothing; it attaches the picture to the
  message box, as everywhere else.

Above a page there is at most one row at a time, in this order: "The agent is using this page" with
Stop, Find in page, an error, a notice, a finished download (with Reveal in Finder or Show in
folder), the offer to import from Chrome, and the site question.

## What a `biorouter serve` page leaves out

A chat served to a web browser ([Browser access](../../deployment/browser-access.md)) has the same
panel, without these:

- **Folders and websites.** The start page says "Folders and websites open in the Biorouter desktop
  app.", and a folder's tab says the same (`DESKTOP_ONLY` in `panel/loadContent.ts`). The field's
  placeholder is "Type the path of a file". There is no files tree, no Open a file…, Open a
  folder… or Open a website, and no bookmarks or visited pages.
- **Select an area.** It is in `⋯`, disabled, with the reason "Sending a region needs the Biorouter
  desktop app: a web browser cannot take a picture of this preview." (`captureOnBrowser.ts`).
- **The file items** other than Copy path, and a figure's Open in browser.
- **Dropping** onto the panel, and **live updates**: nothing is watched. A file the chat's own tool
  calls write is read again instead (`hooks/useArtifactLiveRefresh.ts`, under `ui/desktop/src/`).
- The tab keys (`served: null` in `shortcuts/registry.ts`). Show or hide the side panel still works.

## Related documentation

- [Where a generated artifact is displayed](../artifact-display-surfaces.md): which artifacts draw in the answer, which are cards, and what opens the panel by itself.
- [The built-in browser](../built-in-browser.md): the browser behind a website tab, and the tools the agent drives it with.
- [Keyboard shortcuts](../keyboard-shortcuts.md): every chord, generated from the registry.
- [Browser access](../../deployment/browser-access.md): how `biorouter serve` serves a chat to a web browser.
- [The preview panel in a narrow pane](narrow-panes.md): where the panel goes when a split pane is too narrow for it.
