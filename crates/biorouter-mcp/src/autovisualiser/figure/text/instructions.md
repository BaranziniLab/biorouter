Put data in the answer itself:
- Static charts: call `render_figure({kind: "vega-lite", data: spec})` with inline data. Use fields, rows and layers or a native spec.
- Interactive plots with sliders or frames: use kind `plot`. Get one schema, example or plot guide from `describe_figure`.
- Tables, graphs, forms and choices: use A2UI Express in the answer or `present_surface` with raw `express` source. `describe_catalog` lists the components.
- Related charts: use facets or native concatenation. For older kinds, call `render_dashboard` once.
- Write a file the person asked for with file tools. Use an application for saved data, multiple screens or a separate agent.

For tables, inspect headers and sample rows before plotting. For totals, sum only additive amounts across disjoint groups. Count rows only when each represents one requested unit.

Use scientific defaults unless asked otherwise. Give a descriptive title, known units on numeric axes in each panel and a zero baseline for bars. Verify annotated coordinates. Prefer bars to pies and avoid red with green. Include known source, sample size and uncertainty, never invent them. Only use example data if requested and say so in the subtitle.

Check any returned image against the request and data. Fix issues in at most two revisions with the same `id`. Send the complete revised spec in `data` or `data:{reuse:true,...changes}` for compact charts. For older kinds change appearance with `id` and `look`. Report unresolved problems and claim visual inspection only when you saw the image.

Reserve `custom` HTML for figures the chart tools cannot draw. Views run offline in a sandbox. Never put links, remote files, credentials or permission requests in them.
