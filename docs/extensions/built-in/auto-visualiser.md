# Interactive answers with A2UI

> **What this is.** How to request an interactive answer, choose a figure and author a view that also reads well in text.
> **Status:** Current.
> **Audience:** Biorouter users, agent authors and contributors.

Try asking “North has four available desks and South has seven. Compare the floors and let me choose which one to explore.” In desktop and browser chat, the answer can include a chart and a choice alongside the finding. You can also ask for a plain text answer.

## Using a view

- **Read the finding first.** For example, South has three more available desks than North. In a text terminal, the CLI and TUI give a readable summary. Machine-readable output preserves the structured content.
- **Inspect the evidence.** Sort a table by its column headings, filter or select rows, or zoom and pan across a plot. You can explore a preview while the agent continues writing. A completed view becomes available for questions before the rest of the answer finishes.
- **Ask about one part.** Right-click selected text, a data cell or a plotted point. Choose **Ask about it** to keep that context with your question, or **Copy** for the text alone. The question can include the original row, point, sort order or zoom level you were looking at. Review the included values and edit or remove any of them. You can also use **Ask** on the figure or **Ask about caption**.
- **Choose where to continue.** In the question box, **Add to draft** keeps the question in the composer. **Send** uses the chat’s usual checks and queue. If a draft or attachment is already there, check the combined draft in the composer before sending. Nothing in a question or form is sent until you press **Send** or one of a short question's answer buttons; changing the view, moving a control or typing a question sends nothing. See [asking with questions, forms and controls](../../a2ui/asking.md).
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

Ask one thing with two to twelve answers. Biorouter draws the buttons, **Something else** and **Send**, and the answer is the person’s next message. To hold the turn until the person answers, call `a2ui__present_surface` with `wait: true`. [Asking with questions, forms and controls](../../a2ui/asking.md) covers `Form` and `Controls`, waiting questions, Skip, and who can answer on each surface.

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

Use the tools exposed for this turn. `a2ui__describe_catalog` with no arguments lists components and an example. Pass `{"component":"BarChart"}`, a name exactly as listed, for its schema. Any other name answers with the list and, under `matches`, the components that share a word with it, so `{"component":"Chart"}` names `BarChart` and `LineChart` in one call. For a tool-generated view, pass the Express source **without the tags** as the `express` string to `a2ui__present_surface`. It returns an embedded `application/vnd.a2ui+json` resource and a text summary. Skip the duplicate in prose. A client-only session can use only the tools its client provides.

[ACP clients](../../integrations/acp.md#optional-a2ui-displays) receive a text projection. Clients that advertise A2UI 1.0 with `biorouter:science:v1` in their supported catalogs can also receive structured views through `org.biorouter/a2ui` metadata. Display negotiation grants no additional authority.

On the CLI, TUI or a text-only ACP client, type a reply using the numbered option or label ([the terminal's keys](../../a2ui/asking.md#in-the-terminal)). A field summary includes its type, whether it is required, any default and any numeric bounds. If the text ends with “More content omitted”, ask for a shorter list. The summary fits within 4,096 characters and 64 lines.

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

When someone asks to see a chart in chat, use `a2ui__render_figure` with `kind: "vega-lite"` and either a compact table or native Vega-Lite in `data`. A request for a file, specific library or application takes precedence. Use synthetic data only for a requested example and label it clearly.

Check the column names and several observations first. Count rows only if each row represents one unit you want to count. For example, add monthly visit counts for nonoverlapping periods to get total visits. Adding monthly percentages or cumulative counts can give a misleading result. Label the known units in every panel and verify any annotations against the source.

Omit `id` when creating a chart. For the compact bindings and examples of both input formats, call `a2ui__describe_figure` with `{"kind":"vega-lite"}`.

### A native specification

```json
{
  "kind": "vega-lite",
  "data": {
    "$schema": "https://vega.github.io/schema/vega-lite/v6.json",
    "title": "Available desks by floor",
    "data": {"values": [{"floor": "North", "desks": 4}, {"floor": "South", "desks": 7}]},
    "mark": "bar",
    "encoding": {
      "x": {"field": "floor", "type": "nominal", "title": "Floor", "axis": {"labelAngle": 0}},
      "y": {"field": "desks", "type": "quantitative", "title": "Available desks", "scale": {"zero": true}}
    }
  }
}
```

### A chart from one table

List each observation once. In this example, look for three points with vertical whiskers and a single label at 5 m/s on January 2. The null notes suppress only the other labels.

```json
{
  "kind": "vega-lite",
  "data": {
    "title": "Measured speed by date",
    "subtitle": "Illustrative means and 95% confidence intervals",
    "fields": ["date","mean","low","high","note"],
    "rows": [
      ["2025-01-01",3,2,4,null],
      ["2025-01-02",5,3,7,"Highest mean"],
      ["2025-01-03",4,3,5,null]
    ],
    "types": {"date":"temporal"},
    "labels": {"date":"Date (UTC)","mean":"Speed (m/s)","low":"Speed (m/s)"},
    "layers": [
      {"mark":"rule","x":"date","y":"low","y2":"high"},
      {"mark":"point","x":"date","y":"mean"},
      {"mark":"text","x":"date","y":"mean","text":"note"}
    ]
  }
}
```

The compact form checks supplied bounds and grouping. It does not estimate uncertainty or infer sample size. Keep one value type per column. Numbers default to quantitative. Set `types` to mark numeric categories as nominal or ordinal. Temporal axes use UTC and accept ISO dates or RFC 3339 timestamps with a time zone. Use native Vega-Lite to specify how to handle missing measurements.

For grouped bars, use one bar layer with a row per category and group. Bind `color` to the group. With discrete categories and groups, matching whiskers and points move with the bars. Each line or area needs at least two rows per combination of facet, color and dash. Use `facet` with a field name for comparable panels.

### Mark an event separately

A native specification can give a reference rule its own one-row table. Share only fields that every layer has. Here the rule and the line share the date axis. Keeping speed on the line lets the rule span the panel without inventing a speed for the calibration.

```json
{
  "kind": "vega-lite",
  "data": {
    "title": {"text":"Measured speed by date","subtitle":"Illustrative means. The dashed line marks calibration."},
    "data": {"values":[
      {"date":"2025-01-01","mean":3},
      {"date":"2025-01-02","mean":5},
      {"date":"2025-01-03","mean":4}
    ]},
    "encoding": {
      "x":{"field":"date","type":"temporal","title":"Date (UTC)","scale":{"type":"utc"},"axis":{"tickCount":"day","format":"%b %d, %Y"}}
    },
    "layer": [
      {"data":{"values":[{"date":"2025-01-02"}]},"mark":{"type":"rule","strokeDash":[5,4]}},
      {"mark":{"type":"line","point":true},"encoding":{"y":{"field":"mean","type":"quantitative","title":"Speed (m/s)"}}}
    ]
  }
}
```

### Inspect and revise the preview

Biorouter renders a static PNG offline using Vega-Lite 6.5.0 and Vega 6.4.3. Use `data.values` or named inline datasets. The renderer excludes external data, links and image marks. Large or complex charts can exceed the worker's limits. The result reports the figure id, dimensions and notice count, or an error with guidance on what to check.

Call the tool directly when available. In Code Execution, the script can return just its own calculations. It does not have to print the figure receipt. After a successful render and script, Biorouter shows the figure in chat. On supported vision routes, the agent gets the figure ID and revision instructions with the fresh preview.

The renderer uses Biorouter’s light plot surface, bundled typeface and default palette. Set the native background to black to select the dark plot surface. The renderer tries nearby positions for crowded annotations and can flag possible overlaps. Inspect the image even when there are no notices. Check that each label still points to the intended observation. For a text mark, put `dx`, `dy` and `align` on `mark`. Vega-Lite ignores them in `encoding`. Use separate text layers for different offsets.

The supported vision-capable routes on the built-in Versa Azure endpoint receive at most one fresh PNG in the next model request. Only the last eligible preview in a batch is included. Render and review one figure at a time when each needs inspection. The supported Chat Completions API versions are `2025-01-01-preview` and `2024-10-21`. Supported Responses routes also carry the preview. Deployment overrides, tool bridges and tool shims fall back to text receipts for figure feedback, as do other providers. When the preview is visible, check it against the request and data. Check units, labels, spacing, overlap and clipping. Stop when the chart is correct. Explain any remaining issue and only claim visual inspection when you saw the preview.

Revise one step at a time using the returned `id` in the same chat. Each figure allows two successful revisions per turn. A failed render leaves the previous chart in place. For native charts send the full revised spec in `data`.

For a stored compact chart, `{"id":"fig-7k2m9q","data":{"reuse":true,"width":640}}` keeps the rows and existing layers. Substitute the actual id. Replace `layers`, `labels` or `types` in full when changing that option. Send the complete specification if you change fields or rows, or if the chart was too large to retain.

### On-demand figure guidance

Use `a2ui__describe_figure` with a specific kind when you need its example or schema. Omitting the kind lists the older options. The 32 specialized kinds are available as on-demand guidance or for compatible older workflows. Use [`plot`](plot-figures.md) for controls such as sliders and playback frames, and reserve `custom` HTML for views the chart tools cannot draw. Use facets or concatenation for related Vega-Lite panels. Use `a2ui__render_dashboard` for reports that combine older figure kinds.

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

### Error bars and numbers at risk

A `chart` takes error bars in each dataset: `error`, one number for each value, or `low` and `high`, where each bar ends. `error_is` says what the bars show, such as `"SD"`, `"SEM"` or `"95% CI"`, and `points` holds the raw values, one list for each label. Given raw points alone, Biorouter works out each mean and the SD, SEM or SE that `error_is` names, and the result says what it worked out ([`spread.rs`](../../../crates/biorouter-mcp/src/autovisualiser/spread.rs)). A worked example is [`chart_error_bars.json`](../../../crates/biorouter-mcp/tests/fixtures/figures/chart_error_bars.json).

A `kaplan_meier` figure takes `at_risk`, the numbers at risk printed under the plot, such as `{"times": [0, 12, 24], "rows": {"Arm A": [120, 98, 60]}}`. Give each group as one time and one event for each subject instead of a curve, and Biorouter works out the curve, its 95% interval and the numbers at risk; `"at_risk": false` leaves the table out ([`survival.rs`](../../../crates/biorouter-mcp/src/autovisualiser/survival.rs), `render_kaplan_meier` in `tools_d3.rs`). A worked example is [`kaplan_meier_at_risk.json`](../../../crates/biorouter-mcp/tests/fixtures/figures/kaplan_meier_at_risk.json).

### Custom views take the house style

A `custom` view is HTML, CSS and script of the agent's own. The page it draws in fits it to the house style when it draws, so the agent does not have to ([`custom_template.html`](../../../crates/biorouter-mcp/src/autovisualiser/templates/custom_template.html), `CUSTOM_FRAME` in [`tools_custom.rs`](../../../crates/biorouter-mcp/src/autovisualiser/tools_custom.rs)).

- **The frame is the page's.** The page, the figure and the one element that wraps the whole view take the figure's ground, with no card, border, rounded corners, shadow or filter, and the figure's font. A card the view draws around its chart goes too. The frame touches nothing inside the wrapper, so a diagram's boxes keep their edges.
- **Colors.** The page reads the colors as drawn and changes only those that are not the house's. Colors take the house series in the order the view first used them, shades of one hue take shades of one series color, grays take the house inks, and the view's own ground becomes the page's, in light and dark. Many colors, a run of shades turning one way in hue, a gradient or a diverging scale are kept as drawn, because their order is what they say. A Chart.js chart's dataset colors are read the same way. A look the person chose wins.
- **Text.** Words take the figure's font, except monospace. Words under 12 px on screen are raised to 12 px where they have room, or to less when the person's look asks for smaller text. A raise that would run a word into another word, onto a mark or past its drawing is made smaller, or not made.
- **One title.** The page prints the title, so one heading of the view's own that says it again, word for word or in other words, is hidden. A heading that says something new is kept.
- **Its own scope.** Each script of the view, a module script excepted, runs in a function of its own, so a name it declares at the top, such as `top` or `status`, never meets the window's own. A handler in the markup and a later script still find those names.

The result says what the page fitted, in at most 400 characters after "Custom view created." It names a script that does not parse, with its line and column, and a library the script calls that `libraries` does not name. It says when parts are fixed wider than a phone's frame, about 340 px, so they are cut there, and when a drawing wider than the frame (740 px at most), or one whose words a phone would shrink past reading, is scaled down. Then it lists what was fitted, such as “the heading that repeats the title hidden; 6 colors mapped to the house series and 6 grays to its inks”. It reads what the view writes, not the drawn page, so it is a reminder and not a check (`custom_findings` and `custom_failures` in `tools_custom.rs`).

While the page draws, a view that draws nothing, axes that hold no mark, and marks with no number for a place or outside the drawing are reported to the chat as a render error. A chat whose turn is running, or ended within 15 seconds, hands that back to the agent to fix (`shouldAutoRepairArtifact` in [`BaseChat.tsx`](../../../ui/desktop/src/components/BaseChat.tsx)). When a Code Execution script draws a figure and then stops on an error, the error says the figure is not shown and names the call to make again in the fixed script (`unshown_note` in [`code_execution_extension.rs`](../../../crates/biorouter/src/agents/code_execution_extension.rs)).

## Changing how a figure looks

Ask for the change in words, such as “make the text larger” or “black and white for print”. A figure created with `render_figure` has an id in its result. For native Vega-Lite, send the complete revised spec with the same id. Compact charts can reuse their table. For an older kind, the agent calls `a2ui__render_figure` with that `id` and a `look`, to redraw it with the existing data from this chat ([`figure_source.rs`](../../../crates/biorouter/src/agents/figure_source.rs), `render_figure` in [`tools_dashboard.rs`](../../../crates/biorouter-mcp/src/autovisualiser/tools_dashboard.rs)). To change its data, the agent sends `kind` and `data` with the id.

```json
{"id": "fig-7k2m9q", "look": {"preset": "print", "rules": [{"marks": "TP53", "size": "larger", "label": true}]}}
```

- **Ids belong to one chat.** A figure of another chat is not found, and the agent is told “No figure fig-7k2m9q in this chat; send kind and data.”
- **What a look can set.** `text`, `width`, `height`, `gap`, `palette`, `legend`, `grid`, `labels`, `font`, `x`, `y`, `shapes`, `bars`, `only` and `rules`, plus `preset` (`poster`, `slide`, `print`, `grey` or `colorblind`) and `reset`. The palettes include `okabe-ito`, `tol-muted`, `tol-bright`, `grey`, `viridis` and `cividis`. A rule picks marks by name, by group, by a condition such as `p < 0.01` or as the top few, and sets their color, size, shape, label and more ([`look-words.json`](../../../crates/biorouter-mcp/src/autovisualiser/figure/look-words.json)). `a2ui__describe_figure` with a kind and `look: true` lists every word that kind takes.
- **Looks add up.** A new look is laid over the figure's earlier one. A setting named again replaces its old value, a word that compares, such as `larger`, steps on from the old one, axis settings merge, and rules are added (`merge` in [`look.rs`](../../../crates/biorouter-mcp/src/autovisualiser/look.rs)).
- **Reset.** `"reset": true` takes the figure back to its default look. `"reset": ["palette"]`, or a setting given as `"default"`, takes back only that setting.
- **A look never breaks a figure.** What a figure cannot take is said in one line in the result, and the default stays in its place (`look.rs`). A color that would be hard to see on the light or dark ground is moved, in its own hue, until it reads, and the result says so. Two different colors given as `{"light": …, "dark": …}` are drawn as given in each mode, and the result says when one is hard to see (`paint_own` in `look/marks.rs`, `reach` in `look/color.rs`).
- **Reports.** `a2ui__render_dashboard` takes a `look` for every figure in the report, and a figure's own look wins. To change one figure, the agent sends the report's `id` with `"panels": {"2": {"look": {…}}}`, naming the figure by the number the report prints; `2`, `panel 2`, `Figure 2` and `panel-2` all name figure 2 (`panel_number` in `tools_dashboard.rs`).
- **Custom figures.** `a2ui__describe_figure` with a kind and `source: true` returns that kind's drawing script, to start a `custom` figure from. A custom figure's `input` can be `{"from": "fig-7k2m9q"}`, which draws from that figure's data in this chat. A custom script follows a look when it starts with `const look = V.useLook('custom')` and draws with `look.colors` and `look.style`. Without that call, the result names the settings the script does not follow (`unread` in `look.rs`, [`custom-guide.md`](../../../crates/biorouter-mcp/src/autovisualiser/figure/custom-guide.md)).
- **Where a figure's data is kept.** A figure keeps its kind, data and own look in its result's `_meta`, which no model reads. If the stored source would exceed 512 KiB, the agent must resend the data when revising the figure (`MAX_FIGURE_SOURCE` in `tools_dashboard.rs`). A custom figure's `input` has the same 512 KiB limit (`tools_custom.rs`).
- **Text size.** A figure's words follow Biorouter's Text size setting (`frameDocument.ts`).

### Quick looks

After **Ask about it** on a figure, the message box starts with “About” and the figure's title, and buttons stand above it: **Explain it**, which writes the question for you, and **Larger text**, **Fewer labels** and **Other colors** where they change something in that figure. A table offers **As a chart**, **Summarize it** and **Explain it** (`FigureChips` in `ArtifactActions.tsx`, `quickStarts` in `composerDraft.ts`). A quick look redraws the figure at once and sends nothing.

A quick look stays with the chat, so the figure has it when the chat is opened again ([`figureLooks.ts`](../../../ui/desktop/src/a2ui/figureLooks.ts)). The agent is told of it in one line, and when the agent next changes the figure, its quick looks become part of the figure's own look ([`figure_looks.rs`](../../../crates/biorouter/src/agents/figure_looks.rs)). Picking one does not move the chat in the sidebar. If the chat could not keep a look, the figure says “This look was not saved with the chat.” A chart drawn from an A2UI block has no id, so it keeps its quick looks only while it is on screen.

## Related documentation

- [Plot figures](plot-figures.md): the reference for kind `plot`
- [Asking with questions, forms and controls](../../a2ui/asking.md): how a person answers a `Question`, a `Form` or `Controls`
- [Extensions and skills guide](../extensions-and-skills-guide.md)
- [Figure libraries and offline display](../../desktop-ui/artifact-cdn-assets.md)
- [Environment variables](../../configuration/environment-variables.md) for `BIOROUTER_AUTOVIS_CDN` and `BIOROUTER_AUTOVIS_DEBUG`
- [Tool-selection fixtures](../../../crates/biorouter-mcp/tests/fixtures/autovis-datasets/README.md)
- [Troubleshooting](../../troubleshooting/README.md)
