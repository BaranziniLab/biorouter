# Interactive answers with A2UI

> **What this is.** How to request an interactive answer, choose a figure and author a view that also reads well in text.
> **Status:** Current.
> **Audience:** Biorouter users, agent authors and contributors.

Try asking “North has four available desks and South has seven. Compare the floors and let me choose which one to explore.” In desktop and browser chat, the answer can include a chart and a choice alongside the finding. You can also ask for a plain text answer.

## Using a view

- **Read the finding first.** For example, South has three more available desks than North. In a text terminal, the CLI and TUI give a readable summary. Machine-readable output preserves the structured content.
- **Inspect the evidence.** Sort a table by its column headings, filter or select rows, or zoom and pan across a plot. You can explore a preview while the agent continues writing. A completed view becomes available for questions before the rest of the answer finishes.
- **Ask about one part.** Right-click selected text, a data cell or a plotted point. Choose **Ask about it** to keep that context with your question, or **Copy** for the text alone. The question can include the original row, point, sort order or zoom level you were looking at. Review the included values and edit or remove any of them. You can also use **Ask** on the figure or **Ask about caption**.
- **Choose where to continue.** In the question box, **Add to draft** keeps the question in the composer. **Send** uses the chat’s usual checks and queue. If a draft or attachment is already there, check the combined draft in the composer before sending. Form answers and choices start as drafts. Changing the view, selecting a value or typing a question sends nothing.
- **Keep approvals separate.** Only Biorouter’s own permission and input requests can resolve a pending runtime request. A decision shown in an answer cannot grant access, execute code or approve work.
- **Revisit an answer.** Each view belongs to its original message. Reopening a transcript does not replay actions or re-run a tool. Unfinished blocks and read-only transcripts cannot send a follow-up. If a view is unsupported or incomplete, use the accompanying text.

## Availability and older chats

A2UI is a built-in capability enabled by default. Use **Settings → Advanced → New chats start with** for the default or the chat’s capability controls for one conversation. The configuration key is `extensions.a2ui.enabled`. The bundled MCP server also runs over stdio with `biorouter mcp a2ui`.

A2UI replaces Auto Visualiser. The old names `autovisualiser` and `autovisualizer` remain aliases, including for a saved disabled preference. Existing HTML figures and dashboards still open in the sandboxed artifact panel. You can read an older answer without turning on a tool for a new request.

When you want an interactive view, write Express directly in the answer or call `a2ui__present_surface` directly; it stays a direct tool when Code Execution is on. Calling it inside a script returns a text summary, and a script cannot use it to wait for an answer. Existing scripts can still hand off figure HTML to the sandboxed preview. Supported chart data also has a native preview in the conversation. Opening a saved view does not require a CDN, a remote schema or an external map server. Connecting to a hosted model to ask a question still uses that provider.

## Authoring a useful answer

Use plain prose for a single fact. For comparison, name the measure, units and categories. For exploration, give a short takeaway and let the reader choose one next step. Preserve missing values and disclose any filtering or sampling. Supply a text alternative to every action and describe the difference in words so it survives without color or graphics.

**Prefer A2UI Express.** Write a complete view in assistant prose. Put the opening and closing tags on their own lines, without a Markdown fence. The examples below use code blocks only to show the source. Each tag pair stands alone. Biorouter compiles it locally to A2UI 1.0 and validates the result against the embedded catalog. This needs no remote compiler, repair service or extra model request.

### Compare two categories

South has seven available desks and North has four. The chart labels each floor and gives the unit in the title.

```text
<a2ui>
root = BarChart(title="Available desks by floor", caption="South has three more desks available.", points=[
  {x: 1, label: "North", y: 4},
  {x: 2, label: "South", y: 7}
])
</a2ui>
```

### Offer a choice

Ask one thing with two to twelve answers. Biorouter draws the buttons, **Something else** and **Send**, and the answer is the person’s next message.

```text
<a2ui>
root = Question("Which floor should we explore?", ["North", "South"])
</a2ui>
```

- Start from `root`. Give children unique names, list them in reading order or nest them directly. Keep names short and avoid collisions with generated IDs such as `draft_child`.
- Prefer named arguments. Positional arguments follow catalog property order excluding `id` and `component`. A single `_` skips an optional argument. Use double-quoted strings, numbers, booleans, null, lists and maps as the field allows.
- Initialize data with an assignment and read it using an absolute `$/path` binding. Keep IDs, component names and child references static. Event context takes only relevant strings, numbers, booleans or bindings to those values. The data model stays local. Include only visible values the reader expects to appear in a draft.
- The implicit surface is `answer`. To name one, begin with `surface("desks")`. Use `surface("desks", update=true)` for subsequent changes and `deleteSurface("desks")` to remove it. Keep every operation for that surface in the same block. Start fresh in another block or answer.

### Tools and clients

Use the tools exposed for this turn. `a2ui__describe_catalog` with no arguments lists components and an example. Pass `{"component":"BarChart"}` for the exact schema. For a tool-generated view, pass the Express source **without the tags** as the `express` string to `a2ui__present_surface`. It returns an embedded `application/vnd.a2ui+json` resource and a text summary. Skip the duplicate in prose. A client-only session can use only the tools its client provides.

[ACP clients](../../integrations/acp.md#optional-a2ui-displays) receive a text projection. Clients that advertise A2UI 1.0 with `biorouter:science:v1` in their supported catalogs can also receive structured views through `org.biorouter/a2ui` metadata. Display negotiation grants no additional authority.

On the CLI, TUI or a text-only ACP client, type a reply using the numbered option or label. A field summary includes its type, whether it is required, any default and any numeric bounds. If the text ends with “More content omitted”, ask for a shorter list. The summary fits within 4,096 characters and 64 lines.

### Older JSON messages

Existing integrations may supply an array of A2UI 1.0 message objects as `messages` instead of `express`. Choose exactly one input. Older assistant messages may use an unquoted Markdown fence with only `a2ui` as its language. Each fence is independent. Include creation and updates together as one object, an array or one object per line. The marker can be three or more backticks or tildes, indented up to three spaces. Close with the same character at least as many times. The language tag ignores case.

```a2ui
{"version":"1.0","createSurface":{"surfaceId":"capacity","catalogId":"biorouter:science:v1","components":[{"id":"root","component":"BarChart","title":"Available desks by floor","points":[{"x":1,"label":"North","y":4},{"x":2,"label":"South","y":7}]}]}}
{"version":"1.0","updateComponents":{"surfaceId":"capacity","components":[{"id":"root","component":"DataFrameViewer","title":"Available desks","columns":["Floor","Desks"],"rows":[["North",4],["South",7]]}]}}
```

Each object has a version and one operation. Put properties directly on each component. Use `updateComponents` to supply complete components by ID, `updateDataModel` to change a value and `deleteSurface` to remove the view. A binding such as `{"@path":"/floor"}` reads a JSON Pointer within this view’s data model.

## Local component catalog

Biorouter implements a bounded subset of A2UI 1.0 with the embedded [science catalog](../../../crates/biorouter-mcp/src/a2ui/catalog.json). Choose the smallest view that answers the question.

| Purpose | Components |
| --- | --- |
| Organize a short answer | `Text`, `Column`, `Row`, `Card`, `Divider`, `Notice` |
| Ask the person, or let them move a chart | `Question`, `Form`, `Controls` |
| Read results and inspect content | `DataFrameViewer`, `CodePreview`, `ArtifactViewer`, `Figure` |
| Compare values or distributions | `BarChart`, `LineChart`, `ScatterPlot`, `Histogram`, `Heatmap` |
| Explore relationships and statistical results | `NetworkGraph`, `PipelineGraph`, `VolcanoPlot`, `ManhattanPlot`, `KaplanMeierPlot` |

Keep the block within 1 MiB, 256 messages and 32 surfaces. Each surface supports up to 256 components. Keep each Express scope within 256 data assignments. Stay within 32 levels of nesting, 10,000 rows or points per view, 512 nodes and 2,048 edges per graph. Use local data only. Omit scripts, HTML, links, remote catalogs, credentials and permission requests. The subset excludes templates, arbitrary functions, remote calls, `userMessage` and `sendDataModel=true`. If validation fails, check the component schema, root, child IDs and bindings before retrying with a smaller view.

## Visualization types

For a full figure, call `a2ui__describe_figure` with a kind for its schema and example. Pass that kind and its data to `a2ui__render_figure`. For example, a bar chart takes the following arguments.

```json
{"kind":"chart","data":{"type":"bar","labels":["North","South"],"datasets":[{"label":"Available desks","data":[4,7]}]}}
```

Use `a2ui__render_dashboard` for a report with multiple panels. The built-in renderer packages all figure libraries locally and supplies the offline artifact alongside its A2UI description. A model-authored Figure can describe a result but cannot inject an HTML viewer. Draw most plots with [kind `plot`](plot-figures.md): your table and a short script of layers, such as `plot({x: "dose", y: "viability"}).points()`, checked before the page is made. The other kinds are ready-made figures, examples and not a limit. The 34 kinds are listed below.

| Figure family | Kind |
| --- | --- |
| [A plot of your own table, in layers](plot-figures.md) | `plot` |
| Comparisons and distributions | `chart`, `histogram`, `boxplot`, `bubble`, `area`, `radar`, `donut`, `gauge` |
| Statistical results | `volcano`, `manhattan`, `kaplan_meier`, `forest` |
| Connections and flows | `network`, `sankey`, `chord` |
| Matrices, hierarchies and frequencies | `heatmap`, `treemap`, `sunburst`, `dendrogram`, `wordcloud`, `calendar_heatmap` |
| Diagrams and schedules | `mermaid`, `flowchart`, `gantt`, `sequence`, `mindmap`, `timeline`, `er_diagram`, `state_diagram`, `class_diagram` |
| Geography | `map`, `choropleth` |
| A view of your own, in HTML, CSS and script | `custom` |

## Related documentation

- [Plot figures](plot-figures.md): the reference for kind `plot`
- [Extensions and skills guide](../extensions-and-skills-guide.md)
- [Figure libraries and offline display](../../desktop-ui/artifact-cdn-assets.md)
- [Environment variables](../../configuration/environment-variables.md) for `BIOROUTER_AUTOVIS_CDN` and `BIOROUTER_AUTOVIS_DEBUG`
- [Tool-selection fixtures](../../../crates/biorouter-mcp/tests/fixtures/autovis-datasets/README.md)
- [Troubleshooting](../../troubleshooting/README.md)
