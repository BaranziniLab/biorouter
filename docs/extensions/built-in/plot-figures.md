# Plot figures

> **What this is.** The reference for `render_figure` with kind `plot`: a figure drawn from a table with a short script of layers. It lists the fields, the words a script can use, the limits, and the sentences a call is answered with.
> **Status:** Current. The vendored figure libraries and the figure worker's `vega` role were added on 2026-12-17; no figure kind uses them yet.
> **Audience:** Agent and skill authors, and contributors who change the plot kit, its checks, its page or the figure libraries.

A plot is the figure to draw first. The call carries a table and a script that names layers: points, lines, bars, error bars and the rest. Before any page is made, Biorouter runs the script once in a separate process and tells the model what it drew. The page then draws the same figure in the answer, and it opens in the side panel like any other figure. The other kinds are ready-made figures, examples and not a limit. They are listed in [Interactive answers with A2UI](auto-visualiser.md#visualization-types).

Every example on this page is a case in `crates/biorouter-mcp/src/autovisualiser/figure/plot-cases.json`, the file the Rust and JavaScript tests share, and each one draws.

## A first plot

This call draws a cumulative incidence curve with its confidence band:

```json
{"kind": "plot", "data": {
  "title": "Relapse accumulates over three years",
  "caption": "Cumulative incidence with 95% confidence band.",
  "table": "month,inc,lo,hi\n0,0,0,0.02\n3,0.1,0.068,0.132\n6,0.189,0.145,0.233\n9,0.27,0.214,0.326\n12,0.343,0.275,0.411\n15,0.408,0.328,0.488\n18,0.467,0.375,0.559\n21,0.52,0.416,0.624\n24,0.568,0.452,0.684\n27,0.611,0.483,0.739\n30,0.65,0.51,0.79\n33,0.685,0.533,0.837\n36,0.716,0.552,0.88",
  "script": "plot({x: 'month'}).area({y: ['lo', 'hi']}).line({y: 'inc', step: true}).x('Months since surgery').y({title: 'Cumulative incidence', domain: [0, 1]})"
}}
```

The model is told:

```text
Figure fig-7k2m9q is in the answer. To change how it looks, call render_figure with id "fig-7k2m9q" and a look only; to change its data, send kind and data too. Do not draw it again to show or confirm it. Drawn: 1 area, 1 line.
```

Each figure gets its own id. The part from `Drawn:` on is the receipt: what the script drew, counted by mark. The band is an area between two columns, which is a [span](#spans), and `step: true` draws the line as steps.

## The call

`render_figure` takes `{"kind": "plot", "id"?, "data": {...}, "look"?}`. `id` names a figure already in the chat, to give it a new look or new data. `look` changes colors, sizes and emphasis and leaves the data alone (see [Looks](#looks)). `data` holds:

| Field | What it holds | Limit |
| ----- | ------------- | ----- |
| `title` | What the figure shows. Required. | 160 characters |
| `subtitle` | The source, the sample size or the uncertainty. | 200 characters |
| `caption` | What a reader needs to read the figure. | 600 characters |
| `table` | The data: CSV text, rows, columns, or several tables by name. | 256 KiB as JSON |
| `script` | JavaScript that draws the figure, with the words below. | 32 KiB |
| `layers` | The same figure written without code. | 64 layers, 32 KiB as JSON |
| `controls` | Sliders, lists, switches and frames under the figure. | 4 controls, 16 KiB as JSON |

Give `script` or `layers`, never both. Every other field, such as `plot`, `x`, `y` and `colors` beside `layers`, counts toward one limit of 16 KiB as JSON together. The whole call Biorouter keeps stays under 512 KiB, measured after any linked table is put in. `input` is read as `table`, and a script may read `INPUT` as `TABLE`. Both are older spellings.

`data` may also be sent as JSON written in a string. It is read as the object, and the chat keeps the object. A string that does not parse is refused with a sentence that says where it breaks.

## The table

`table` is CSV text (the shortest), rows as `[{...}]`, columns as `{"name": [...]}`, or several tables by name, each in any of those spellings. The script reads it as `TABLE`, parsed to rows once whatever its spelling, so `TABLE.map(...)` always meets rows. Several tables are `TABLE.a`, `TABLE.b`, each rows.

This call keeps one patient's doses and events as two tables:

```json
{"kind": "plot", "data": {
  "title": "The dose was raised on day 28, held for two weeks after grade 3 neutropenia, then cut back",
  "caption": "Bars show the daily dose; markers show adverse events and scans for one patient.",
  "table": {
    "doses": [
      {"start": 0, "end": 28, "dose": 100},
      {"start": 28, "end": 56, "dose": 150},
      {"start": 56, "end": 70, "dose": 150, "held": true},
      {"start": 70, "end": 112, "dose": 100}
    ],
    "events": [
      {"day": 9, "event": "Rash grade 1"},
      {"day": 31, "event": "Neutropenia grade 3"},
      {"day": 58, "event": "Dose held"},
      {"day": 84, "event": "Scan: partial response"},
      {"day": 45, "event": "Scan: stable"}
    ]
  },
  "script": "plot(TABLE.doses, {x: ['start', 'end'], y: 'dose'}).bars().points(TABLE.events, {x: 'day', y: () => 185, label: 'event'}).x('Day on treatment').y({title: 'Dose (mg)', domain: [0, 200]})"
}}
```

```text
Drawn: 4 bars, 5 points. At 760px 1 name had no free place and reads on hover: Scan: stable. At 360px 2 names had no free place and read on hover: Scan: partial response, Scan: stable.
```

CSV text is also the plainest spelling for the [secret guard](../../security/secret-guard.md#which-string-is-a-figures-script). In rows, a column's name decides how the guard reads its cells: a column named `script` or `description` is read as a command, and one named `file` or `path` as a path. A cell is refused only when it names a secret file, but CSV text has no such columns: it is read as prose.

### A table from another figure

A table, or one table of several, may be `{"from": "<figure id>"}` to draw from a figure already in the chat. A plot gives its own table, and a custom figure gives its `input`. Any other kind holds no table, so a link to it is refused. Only the calling chat's figures are found, and a call that may not read the chat finds none. The sentences for a link that does not work are in [What is refused before anything runs](#what-is-refused-before-anything-runs).

## The script

The script is plain JavaScript in strict mode. It may reshape `TABLE` first, make several plots and arrange them, and call `plot()` on rows it built. It has these names: `plot`, `row`, `column`, `facet`, `stats`, `TABLE` and `VALUE`. It has no network, no import and no `eval`.

This script draws mean body weight by genotype and treatment, with error bars, every mouse and three significance brackets:

```js
plot({x: "genotype", y: "weight", color: "treatment"})
  .bars({of: "mean"})
  .errors({by: "sem"})
  .points()
  .bracket(["WT", "Vehicle"], ["WT", "Drug"], 0.41)
  .bracket(["Het", "Vehicle"], ["Het", "Drug"], 0.002)
  .bracket(["KO", "Vehicle"], ["KO", "Drug"], 0.0004)
  .y("Body weight (g)")
```

```text
Drawn: 6 bars, 6 error bars, 36 points, 3 brackets.
```

### Starting a plot

`plot(table?, {x, y, color, shape, name, height, aspect})` starts a plot. With no table it uses `TABLE`. A channel is a column name in quotes, or a function of the row, `(row, i, rows) => value`. `color` is a column (text gives groups, numbers give a color scale), a color word such as `terracotta` or `navy`, or `#rrggbb`. `aspect: 1` makes one unit as long on x as on y.

### Layers

Each layer may take its own table first, then its options. It inherits the plot's channels.

| Layer | Draws | Its own options |
| ----- | ----- | --------------- |
| `.points()` | a point for each row | `of`, `label`, `open`, `shape`, `size`, `name` |
| `.line()` | a line through the rows, or a curve of a function | `series`, `order: "given"`, `step`, `dash`, `weight`, `domain` |
| `.area()` | an area down to zero, or a band between two columns | `stack`, `step` |
| `.bars()` | a bar for each row or group | `of`, `stack`, `label` |
| `.errors()` | error bars | `by`, `of`, `weight` |
| `.box()` | a box and whiskers for each group | |
| `.density()` | a smooth distribution | `side`, `trim` |
| `.hist()` | a histogram | `bins` |
| `.tiles()` | the cells of a heat map | `label` |
| `.text()` | words | `text`, `anchor`, `dx`, `dy`, `italic` |
| `.links()` | segments between two places | `arrow`, `dash`, `weight` |
| `.fit()` | a straight line fitted to each color group, with its 95% confidence band | |
| `.ellipse()` | a normal ellipse for each color group | `level`, 0.95 unless given |
| `.rule()` | a reference line | `x`, `y`, or `slope` and `intercept`; `name`, `dash` |
| `.band()` | a shaded range | `x` or `y` as `[a, b]`; `name` |
| `.bracket(a, b, p)` | a significance bracket | stars from a number `p`, or a text |
| `.draw((pen) => ...)` | anything else, on the plot's scale | `pen.x(v)`, `pen.y(v)`, `pen.line`, `pen.path`, `pen.circle`, `pen.bar`, `pen.text`, `pen.color` |

The layers from `.points()` to `.ellipse()` also take `x`, `y`, `color`, `hover` (a column shown on hover), `as` (the layer's own name, for looks and sentences) and `legend: false`, which keeps the layer's groups out of the key. `plot({legend: false})` keeps every layer's groups out, unless a layer says otherwise. All of them but `.text()` take `opacity`, a number from 0 to 1. `.errors()` takes `weight`, as `.line()` and `.links()` do: `.bars({of: "mean", opacity: 0.55}).errors({by: "sem", weight: 2})`. `.text()`, `.rule()`, `.band()` and `plot()` take no `opacity`, and the sentence that refuses it says what to use instead. The options most scripts need:

- `of` joins the rows that share one place: `"mean"`, `"median"`, `"count"`, `"sum"`, `"min"` or `"max"`.
- `by` on error bars is `"sem"`, `"sd"` or `"ci"` around the mean, `"iqr"` or `"range"` around the median, or a column that holds the half width.
- `stack` is `true`, or `"share"` for shares of the whole.
- `dash` is `true`, `"dashed"`, `"dotted"`, `"dashdot"`, `"long"`, `"solid"`, or numbers as `"6 4"`. A rule is dashed unless it says `dash: false`.
- On an axis of names, bars, boxes and densities stand side by side by color, and points and error bars over them do too. `dodge: true` or `dodge: false` decides for any layer, and `shift: 0.2` places one by hand.
- A number on an axis of names is a place: 0 is the first name, 0.5 is halfway to the second.
- A line joins its points in x order. `order: "given"` keeps the table's order.

Words from other libraries are read where they mean the same thing: `colour` and `fill` as `color`, `xend` as `x2`, `nudge_x` as `dx`, ggplot2's `position` and `group`, and layer names such as `scatter`, `geom_point`, `errorbar` or `violin`. A word the kit does not know is refused with the words it does take, and `alpha` or `transparency`, on a layer that takes `opacity`, with `Did you mean "opacity"?` as well.

### Axes, colors and titles

- `.x("Dose (nM)")` names the x axis. `.x({title, log, domain, names, reverse, hide, italic, format, ticks, zero})` sets more. `.y()` is the same. A title's last bracket is its unit.
- `.colors({Up: "terracotta", Down: "blue", Other: "gray"})` gives each group a color. `.colors({log: true})` spreads a number color over decades.
- `.shapes({Response: "triangle-right"})` gives a group a shape.
- `.title("A panel")` names one panel. The figure's own title is the `title` in `data`.

A plot gives its groups the ten muted colors of the figure style in turn. Past the tenth, each group is drawn in gray, and the receipt names those groups in one sentence: `Groups past the tenth (Lambda, Mu) share the gray; group them or split the figure.` Past three names it counts the rest, as `(Lambda, Mu, Nu and 2 more)`. A group the script colors itself with `.colors()` is not named, and neither is a quiet name such as `Other` or `NS`, which is gray on purpose and uses up no color.

### Spans

A channel given as two columns, `x: ["start", "end"]` or `y: ["lo", "hi"]`, is one span for each row. `x: "start", x2: "end"` is the same span.

| Layer | When the other axis holds numbers | When the other axis holds names |
| ----- | --------------------------------- | ------------------------------- |
| `.bars()` | a bar over the span, from 0 to the other value | a lane over the span |
| `.line()` | a segment for each row | a segment for each row |
| `.errors()` | an interval with caps | an interval with caps |

On `.area()`, a span on y is a band between the two columns, as in the first example. The two-table example above draws its doses as bar spans. This forest plot draws each interval as a line span over names, and prints the numbers in a plot of words at its right:

```js
plot({y: 'label', x: 'hr'}).line({x: ['lo', 'hi'], color: 'ink'}).points().rule({x: 1}).right(plot({y: 'label'}).text({x: () => 0, text: 'text', anchor: 'start'}).x({hide: true, domain: [0, 1]}), {size: 0.4}).x({log: true, domain: [0.3, 2.2], title: 'Hazard ratio (95% CI)'}).y({names: ['Overall','Age: <65','Age: 65 or older','Sex: Female','Sex: Male','Stage: I-II','Stage: III-IV','PD-L1: Low','PD-L1: High']})
```

```text
Drawn: 9 segments, 9 points, 1 reference line, 9 words.
```

### Arranging panels

- `row(a, b)` puts plots side by side, and `column(a, b)` one above another. Panels share axes and get letters. `row(a, b, {letters: false})` leaves the letters out.
- `facet(table?, "column", (rows, name) => plot(rows, {...}))` draws one panel for each value of a column, titled with that value and with no letters.
- `a.above(b, {size: 0.3})`, `.below`, `.left` and `.right` put plot `b` on the axis it shares with `a`. A side plot of words only is as wide as its longest word.
- `.zoom({x: [0, 4]})` and `.inset(plot)` add an inset.

Two views of one enzyme, side by side, with a curve of a function in the first:

```js
const a = plot(TABLE, {x: 's', y: 'v'}).line((x) => 100 * x / (6 + x)).points().x('Substrate (mM)').y('Rate (µM/min)').title('Michaelis-Menten');
const lb = TABLE.map(r => ({inv_s: 1 / r.s, inv_v: 1 / r.v}));
const b = plot(lb, {x: 'inv_s', y: 'inv_v'}).points().fit().x('1/[S] (1/mM)').y('1/v (min/µM)').title('Lineweaver-Burk');
row(a, b)
```

```text
Drawn: 2 panels, 1 line, 14 points, 2 fitted lines.
```

One panel for each site:

```js
facet(TABLE, 'site', (rows, name) => plot(rows, {x: 'week', y: 'titer'}).points().line().title(name).x('Week').y('Titer'))
```

```text
Drawn: 6 panels, 36 points, 6 lines.
```

### Statistics

`stats.mean(values)`, and in the same way `sd`, `sem`, `median`, `quantile(values, p)`, `ci(values)` (its two ends) and `stars(p)`. This Bland-Altman plot computes its bias and limits of agreement before it draws:

```js
const diff = TABLE.map(r => r.b - r.a), bias = stats.mean(diff), sd = stats.sd(diff);
const pts = TABLE.map(r => ({m: (r.a + r.b) / 2, d: r.b - r.a}));
plot(pts, {x: 'm', y: 'd'}).points().rule({y: bias, name: 'Bias ' + bias.toFixed(1)}).rule({y: bias + 1.96 * sd, name: '+1.96 SD'}).rule({y: bias - 1.96 * sd, name: '-1.96 SD'}).x('Mean of the two meters (mg/dL)').y('New minus old (mg/dL)')
```

```text
Drawn: 60 points, 3 reference lines.
```

## Without a script

`layers`, with `plot`, `x`, `y` and `colors` beside it, writes one plot without code. Each layer's `mark` is a layer's name, and its other keys are that layer's options. With the table of the body weight example, these fields draw the same figure as its script:

```json
{
  "plot": {"x": "genotype", "y": "weight", "color": "treatment"},
  "layers": [
    {"mark": "bars", "of": "mean"},
    {"mark": "errors", "by": "sem"},
    {"mark": "points"},
    {"mark": "bracket", "a": ["WT", "Vehicle"], "b": ["WT", "Drug"], "text": 0.41},
    {"mark": "bracket", "a": ["Het", "Vehicle"], "b": ["Het", "Drug"], "text": 0.002},
    {"mark": "bracket", "a": ["KO", "Vehicle"], "b": ["KO", "Drug"], "text": 0.0004}
  ],
  "y": "Body weight (g)"
}
```

```text
Drawn: 6 bars, 6 error bars, 36 points, 3 brackets.
```

Panels, side plots, insets, reshaping and controls need a script.

## Controls

Up to four controls stand in one row under the figure:

| `type` | Control | Its fields |
| ------ | ------- | ---------- |
| `number` | a slider | `min` and `max` (both required), `value`, `step`, `log`, `unit` |
| `choice` | a list to pick from | `options` (two or more), `value` |
| `boolean` | a switch | `value` |
| `frames` | a slider with Play | `values` (two or more), `value`, `every` (milliseconds a step, 400 unless given), `autoplay` |

Each also takes `name` and `label`. `controls` is a list, or an object keyed by name. `slider` and `range` are read as `number`, `select` as `choice`, `toggle`, `checkbox` and `switch` as `boolean`, and `animation`, `play` and `time` as `frames`. With no `type`, `values` makes frames, `options` makes a list and a `true` or `false` value makes a switch.

The script reads a control as `VALUE.name` and runs again when it moves. Number axes stay still while a control moves: before the figure is shown, the script also runs at each control's two ends and middle, and at every frame up to 60, and the axes cover all of those runs, unless the script set a `domain`. A frame replaces the marks; nothing is animated between frames. `autoplay` does not start Play for a person who asked their system for reduced motion.

This time course steps through the days with Play:

```json
{
  "controls": [{"name": "day", "label": "Day", "type": "frames", "values": [0,3,6,9,12,15,18,21], "value": 21, "every": 500}]
}
```

```js
const seen = TABLE.filter((r) => r.day <= VALUE.day)
plot(seen, {x: "day", y: "volume", color: "group"})
  .line({series: "mouse", weight: 0.5})
  .line({of: "mean"})
  .errors({by: "sem"})
  .points({of: "mean"})
  .x("Days after the first dose")
  .y("Tumor volume (mm³)")
```

```text
Drawn: 18 lines, 16 error bars, 16 points. Controls: day = 21.
```

**Use these values** is a button at the end of the row. It shows once a control has moved, in a live chat's answer and in its side panel. It puts `Use these values:` and one `label: value` line for each control into the composer as a draft, and never sends it. In History, a shared chat, a report and an application, the controls still move and the button is hidden.

## The receipt

The script runs once before the page is made, at 760 and 360 pixels, the two widths a chat uses. Its receipt counts the marks, then gives each control's value, then says every problem it found at either width. A call whose script fails or draws nothing is refused with its receipt, and no page is made. These receipts come from the cases of mistakes a model makes:

| The script | The model is told |
| ---------- | ----------------- |
| misspells a column | `This figure could not be drawn. bars: no column "genotyp" for x. Did you mean "genotype"? The table has genotype, treatment, weight. Line 1: plot({x: "genotyp", y: "weight"}).bars({of: "mean"})` |
| uses an option the layer does not have | `This figure could not be drawn. points has no option "alpha". Did you mean "opacity"? It takes x, y, color, hover, as, shape, size, name, label, width, shift, of, open, dodge, legend, opacity. Line 1: plot({x: "genotype", y: "weight"}).points({radius: 3, alpha: 0.5})` |
| asks for a layer the kit does not have | `This figure could not be drawn. plot has no .pie(). Its layers are .points, .line, .area, .bars, .errors, .box, .density, .hist, .tiles, .text, .links, .fit, .ellipse. Line 1: plot({x: "genotype", y: "weight"}).geom_point().pie()` |
| throws an error | `This figure could not be drawn. TypeError: r.weight.toFixed is not a function. Line 1: const m = TABLE.map((r) => r.weight.toFixed(1))` |
| makes a plot with no layer | `Nothing was drawn. A plot has no layer, so it is empty. Add one, as .points().` |
| reads a table with one row that holds no number | `Drawn: 5 points. points: 1 row of 6 left out: no number in "weight" (row 5 holds "NA").` |
| puts two rows in one bar | `Drawn: 5 bars. bars: 1 row of 6 left out: no number in "weight" (row 5 holds "NA"). bars: 2 rows share one place (WT, Vehicle), so bars cover each other. Say of: "mean", or stack: true.` |
| reads several tables without naming one | `This figure could not be drawn. points: TABLE holds several tables (a, b). Name one: plot(TABLE.a, {...}). Line 1: plot({x: "genotype", y: "weight"}).points()` |
| fails at one value of a control | `Drawn: 5 points. Controls: floor = 22. With floor = 40 the script fails: no mouse is heavier than 40. Line 2: if (!keep.length) throw new Error("no mouse is heavier than " + VALUE.floor)` |
| writes words from another table over heat map cells they do not label | `Drawn: 12 cells, 3 words. At 760px 3 words of text sit on cells they do not label: "TP53", "MYC", "EGFR". Put them in a plot beside the cells, as .right(plot(table, {y}).text({...}), {size: 0.3}). At 360px 3 words of text sit on cells they do not label: "TP53", "MYC", "EGFR". Put them in a plot beside the cells, as .right(plot(table, {y}).text({...}), {size: 0.3}).` |
| would draw more than 50,000 marks | `This figure could not be drawn. The plot would draw 50,001 marks; it draws 50,000 at most. Join rows with of, or bin them with .hist().` |

A word that comes from a cell's own row, or names the cell's place, is that cell's label and is not counted here. A plot draws 50,000 marks at most. That refusal is about the whole figure, so it names no line of the script.

The page checks the figure again at the width it is drawn at. In a live turn, a problem it finds there goes back to the model, as any figure's drawing problem does.

### What is refused before anything runs

The server checks the call before it runs the script, and refuses it with one of these sentences:

| When | The sentence |
| ---- | ------------ |
| `data` is JSON in a string that does not parse | `` `data` is a JSON string that does not parse (it ends before its last }); send the object itself, not a string. `` |
| the title is blank | `` `title` is empty. Say what the figure shows. `` |
| a field is too long | `` `title` has 161 characters; the limit is 160. Shorten it. `` |
| the script is too large | `` `script` is 40 KiB; the limit is 32 KiB. Shorten it or move data into `table`. `` |
| the table is too large | `` `table` is 301 KiB; the limit is 256 KiB. Summarize the data or leave out the columns the figure does not use. `` |
| there are too many layers | `` `layers` has 65; the limit is 64. Draw it with a script. `` |
| there are too many controls | `controls: at most 4 fit under a figure, not 5.` |
| the layers are too large as JSON | `` `layers` is 41 KiB as JSON; the limit is 32 KiB. Move data into `table`. `` |
| the controls are too large as JSON | `` `controls` is 21 KiB as JSON; the limit is 16 KiB. Give fewer options or values. `` |
| the fields beside the table are too large | `` `colors` and `x` are 19 KiB as JSON together; the limit is 16 KiB. Move data into `table`. `` |
| both a script and layers | `Give script or layers, not both.` |
| neither | `Give a script, as plot({x, y}).points(), or layers.` |
| the script loads something | `A figure runs offline: remove fetch( and put the data in table.` |
| a linked figure is not in the chat | `` No figure fig-x in this chat; send its data as `table`. `` |
| a linked figure holds no table | `` Figure fig-x holds no table; put the data itself in `table`. `` |
| a linked figure was too large to keep | `` Figure fig-x is too large to draw from by its id; put the data itself in `table`. `` |

For `data` in a string, the words in parentheses say where it breaks, such as `it ends inside a quoted string`, `it ends before its last }`, `it is empty`, or a line and a column. The fields beside the table are named largest first: up to four by name, or the largest and how many others.

The offline check looks for `fetch(`, `new XMLHttpRequest`, `new WebSocket`, `new EventSource`, `import(` and an `import` line. It gives a model that meant well a plain sentence. It is not the boundary: the page's sandbox and its offline policy are.

## Looks

A look changes how a figure looks and leaves its data alone. `describe_figure` with `{"kind": "plot", "look": true}` lists what a plot's look can name: its marks by type, their groups, their names and their rank. A look is judged against what the script drew, so it can name real marks. With `"look": {"only": {"top": 3}}` beside the data of the body weight example, the model is told:

```text
Look: now only top 3 (Het, KO, KO) in color, the rest gray.
```

A later look needs only the figure's id and the look. Biorouter runs the script again on the data it kept, to judge the new look. When no figure check can run, the look is left to the page, which applies it as it draws.

A look's `bars` setting turns the bars of a bar chart, kind `chart`, upright or sideways. It also reads `orientation` and `direction`, words such as `vertical` and `horizontal`, and a short request such as `make the bars horizontal`. A plot does not take it, and says `Look: Not applied as asked: bars: only a bar chart of named groups can turn its bars.` Its bars run as the script draws them. For bars that lie sideways, put the names on y and a span on x, which draws a lane for each row (see [Spans](#spans)).

## Reports

A panel of `render_dashboard` draws a plot when its figure is `{"tool": "render_figure", "params": {"kind": "plot", "data": {...}}}`. A report keeps the plot kit once, however many plots it has. A panel whose script fails becomes an error card that names the problem, and the report's text lists it. Controls move inside a report, and **Use these values** is hidden there.

## The figure check

The script is run by the binary that runs the figure server: `biorouterd` for the desktop app and `biorouter serve`, and `biorouter` for a chat in the terminal. That binary starts itself again as `<exe> __br-figure-worker plot`, reads what was drawn from its answer, and ends it. The worker is a separate process, so a script that runs away cannot take a chat or the daemon with it.

| Limit | Value |
| ----- | ----- |
| Time for the script, both widths and every control value tried | 15 seconds, and 150 in a debug build, which runs the engine unoptimised |
| Memory | 768 MiB |
| Turns of one loop | 3,010,560 |
| Nested function calls | 256, as in [Code Execution](code-execution.md) |
| Answer | 1 MiB |
| Checks at once | 4; a call waits for a free place, and the wait does not count as its time |

The worker starts with an empty environment. The JavaScript engine it runs is given no file, network or process access, and refuses `eval` and `Function`. A path or a command written in a script opens nothing. A script stopped by a limit is refused with one of these sentences:

```text
The script ran for 15 s and did not finish; nothing was drawn.
The script used more than 768 MiB of memory and was stopped; nothing was drawn.
The script ran one loop more than 3 million times and was stopped; nothing was drawn.
The script called functions too deeply and was stopped; nothing was drawn.
The figure check stopped before it finished; nothing was drawn. Try again, and if it stops again, make the script smaller.
```

When no check can run in a process, the figure is still made, and the model is told `The page says what was drawn.` in place of a receipt. The page then checks the figure itself.

The page is the boundary. It is a sandboxed frame with no network and no access to the app, under the same offline policy as every figure. The script also runs inside a function where `fetch`, `XMLHttpRequest`, `WebSocket` and their kind are `undefined`, so a call to them fails at once with a clear error. The secret guard reads the script as text, as [Free text](../../security/secret-guard.md#free-text) describes.

## The figure libraries

Biorouter carries its own copies of the figure libraries it draws with, so nothing is fetched when Biorouter is built or when a figure is drawn. They are vendored in `crates/biorouter-mcp/src/autovisualiser/figure/lib/`, each package with its own licence file and `package.json`:

| Package | Version | Licence | What is kept |
| ------- | ------- | ------- | ------------ |
| `vega` | 6.4.3 | BSD-3-Clause | `build/vega.js`, the unminified build; the minified one makes the worker's JavaScript engine panic |
| `vega-lite` | 6.5.0 | BSD-3-Clause | the published `vega-lite.min.js` under `upstream/`, `vega-lite.es2020.min.js` derived from it for the worker's engine, and `build/vega-lite-schema.json` |
| `vega-interpreter` | 2.3.3 | BSD-3-Clause | its source under `upstream/` and `vega-interpreter.min.js` built from it, so a Vega expression runs without `new Function` |
| `vega-tooltip` | 1.1.1 | BSD-3-Clause | its source under `upstream/` and `vega-tooltip.min.js` built from it |
| `plotly.js-strict-dist-min` | 4.3.1 | MIT | the whole published package |

- **The pin.** `figure/lib/pin.json` records each package's name, exact version, registry tarball, npm integrity (SHA-512) and licence, and the size and SHA-256 of every file. Each of the three derived files records its source, the source's SHA-256, the esbuild version (0.27.3) and the exact arguments it was built with.
- **The guard.** `scripts/check-vendored-figure-libraries.sh` checks the folder against the pin in both directions: a file that is edited, missing or not listed fails, Plotly must hold exactly the published file list, and no file may be ignored by git, be a symbolic link or be subject to end-of-line conversion (`.gitattributes` marks the folder `-text linguist-vendored`). Its `--self-test` seeds each fault and fails if the check misses one. It needs Python and git, not Node, and runs in CI's `guards` job (`.github/workflows/rust.yml:269`) and in `just check-everything` (`Justfile:32`).
- **Updating a library.** `node scripts/vendor-figure-libraries.mjs --vendor <empty folder>` is the only step that reaches the npm registry, and a person runs it when a version changes. It downloads each package by its exact version, refuses a tarball whose integrity is not the pinned one, derives the three files with the esbuild that `ui/desktop` pins, writes the pin and checks the result before it replaces the folder. No package is installed and no package script runs. `--check-derived` re-derives offline and fails when a derived file, its record or its source disagrees, or when the installed esbuild is not the pinned one; it runs with its `--self-test` in CI's `Static checks` (`.github/workflows/frontend.yml:108`).
- **What a binary carries.** Only the libraries a binary uses are embedded. `crates/biorouter-mcp/build.rs` compresses Vega, the lowered Vega-Lite and the interpreter with brotli, 338,648 bytes from 1,679,892 (measured 2026-12-17), and `figure_libraries::text` decodes each once per process (`crates/biorouter-mcp/src/autovisualiser/figure_libraries.rs:52`). Plotly, the tooltip and the Vega-Lite schema stay vendored and guarded, and no binary carries them yet. The release size ceilings in `scripts/smoke-test-release-artifacts.sh` grew by 380,544 bytes for them.

### The vega role

The figure worker has a second role beside `plot`: `<exe> __br-figure-worker vega` dry-runs a Vega-Lite or Vega spec the way the plot role runs a script (`Role`, `crates/biorouter/src/figure_worker.rs:58`). It runs in the same separate process with the same empty environment, sandbox and limits as the table above; `spawn_role_within` (`figure_worker.rs:439`) is the one place a worker of either role is started. The role loads what its JavaScript engine lacks (`figure/vega/shims.js`), a small software canvas for the label transform (`figure/vega/canvas-shim.js`), Vega, the lowered Vega-Lite and the interpreter, then `figure/vega/dry.js`, which compiles the spec, parses it with no code made from strings, runs a headless view and reads its scenegraph (`vega_context`, `figure_worker.rs:691`). A worker started with a role it does not know, or with anything after the role, exits with status 2 (`run_if_invoked`, `figure_worker.rs:317`).

Its answer is read as untrusted text (`VegaAnswer`, `crates/biorouter-mcp/src/autovisualiser/plot_runner.rs:183`): whether anything drew; a one-line receipt such as `Drawn in 400 by 300 px: 24 symbols; 2 axes, 1 title.`; at most 20 problems of at most 300 characters each, each with a level (`error` when nothing was drawn, `fixed` when it was put right, `check` when it is worth a look) and the step that found it; the box of each visible mark; and the words the figure shows. A run stopped by a limit gets the same sentences as a plot.

In this build no figure kind calls the vega role (`run_vega`, `plot_runner.rs:283`, has no caller outside tests). It is held to Node instead: `scripts/figure-vega-reference.mjs` draws every case of `figure/vega/engine-cases.json` in Node with the same files in the same order and writes `engine-cases.node.json`, and `crates/biorouter/tests/vega_dry_run.rs` requires the worker's answers to equal Node's, field by field. Its `--check` mode runs in CI's `guards` (`rust.yml:325`) and fails when a case, a shim, `dry.js` or a library changed and the reference was not written again.

## In each client

- **The desktop app and `biorouter serve`.** The plot is drawn in the answer and opens in the side panel at the panel's width. Its PNG and SVG pictures, Copy data and the data table work as for any figure. The data table lists every table the script read; with several, a `Table` column comes first.
- **The terminal and ACP.** These get the figure's text: the counts, the tables, then the caption. For the body weight example it begins `Plot: 6 bars, 6 error bars, 36 points, 3 brackets. Table: 36 rows (genotype, treatment, weight).`
- **A2UI views.** The catalog's `Figure` component takes `plot` as a `kind`, so a view can describe a plot like any other figure. A2UI Express has no plot words of its own.

## Older chats

No stored figure changes. A plot's page carries its own kit, so a saved or shared chat draws it as it was made. A stored page runs its script again without a new check: it passed one when it was made. Every other kind keeps drawing from its stored page and data.

## Related documentation

- [Interactive answers with A2UI](auto-visualiser.md): the A2UI server, its five tools and every figure kind.
- [Where a generated artifact is displayed](../../desktop-ui/artifact-display-surfaces.md): where a figure appears in each transcript and in the side panel.
- [How A2UI figures work offline](../../desktop-ui/artifact-cdn-assets.md): why a figure needs no network to draw.
- [Secret guard](../../security/secret-guard.md): how a figure's script and table are read at dispatch.
- [Code Execution](code-execution.md): the sandbox whose limits the figure check shares.
- [Continuous integration: what runs when](../../testing/continuous-integration.md): the `guards` and `Static checks` steps that hold the vendored libraries and the Node reference.
