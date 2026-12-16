# The preview panel

> **What this is.** The working documents for expanding BioRouter's artifact side panel from a
> viewer of things the agent made into a working surface the user and the agent share.
> **Status:** Current. The plan was approved and all six phases are implemented and merged to
> `main`.
> **Audience:** contributors changing the panel, and anyone reading the plan behind what shipped.

The artifact side panel (`ui/desktop/src/components/artifacts/`) is where an application, a written
file, a directory or a website opens, and where a figure drawn in the answer opens when the person
asks.
This folder holds the survey of
what it does today and the plan to widen it along five axes: more image formats, Office documents
it can already partly render, live websites, an annotation channel back into the chat, and a way
for the agent to see what the user is looking at.

Start with the [current-state survey](current-state.md) — three of the five things the expansion
was scoped to add turned out to be partly or wholly present already, and one of the two that are
genuinely absent is absent because of an explicit security ruling with a test pinning it. The
[expansion plan](expansion-plan.md) holds the decision records; the
[implementation record](implementation-record.md) is what actually happened, including where the
two diverge.

## Documents

| Document | What it covers |
|---|---|
| [The preview panel as it stands today](current-state.md) | The measured survey: every render branch, the six supported image formats and the four lists that must agree for a seventh, the already-shipped Office renderers, the CSP and the closed-set frame-navigation policy, every cap, and the test coverage holes. The evidence base for the plan. |
| [Preview panel expansion plan](expansion-plan.md) | The plan itself: decision records, five workstreams with their sequencing, the security analysis for embedding live web content, and the testing strategy. **Approved and executed.** |
| [The preview panel in a narrow pane](narrow-panes.md) | Where the preview goes when a split pane is too narrow to seat it beside the conversation: beside at 800px and wider, stacked above the conversation below that, never over it. The rule's numbers, the one grid that implements it, the measuring phase, folding, the transcript's bottom anchor, what the motion pass can rely on, and which test pins what. |
| [The side panel's bar](panel-bar.md) | The panel as it behaves now: the bar's controls for each kind and the order they fold in, the start page, dropping files, keys and where the cursor goes, selecting an area, document zoom, the files tree and folder listing with their limits and live updates, the question before the agent reads a website, and what a `biorouter serve` page leaves out. |
| [What shipped, and what was measured](implementation-record.md) | The execution record: the three places the implementation departed from the plan and why, what was verified against real Electron and a real browser (including the permission bypass, reproduced), the three bugs the tests caught while being written, and what is deliberately still open. |

## Related documentation

- [Where a generated artifact is displayed](../artifact-display-surfaces.md): which artifacts draw in the answer and which open the panel, and the record of what the removed inline renderer cost.
- [How A2UI figures work offline](../artifact-cdn-assets.md) — local libraries, older saved figures and the artifact sandbox.
- [Renderer testing traps](../renderer-testing-traps.md) — why a frontend test passes while the code it covers is broken.
