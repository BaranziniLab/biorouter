Before writing a custom view, check whether `plot` draws it (layers, side plots, text columns, panels, sliders, frames); custom is for what no plot can draw.

Pass `title`, `html`, and if you need them `css`, `script`, `caption` and `libraries` (`d3`, `chartjs`, `leaflet`, `mermaid`). The page already has the person's font, text size and colors; the conversation shows through it; it draws the title and caption and fits its own height. Set none of those.

- Draw straight on the conversation: no card, border, background, shadow, gradient, 3D, emoji, button or second title. Say the finding in `title` and the method in one `caption` line.
- Color only with `var(--fig-ink)`, `--fig-muted` (caption), `--fig-hairline`, `--fig-fill` (diagram boxes), `--fig-series-1` to `-6`, `--fig-other`, `--fig-up`, `--fig-down`.
- One series is quiet blue, two are blue and terracotta. Name a background group "Other" and it turns gray. Never plain red, yellow or blue.
- Two axis lines with ticks. A number axis is titled with its unit, `Time (Months)`; names along an axis need no title. No grid; one zero line only where values cross zero. In Chart.js set `grid: {display: false}` on every scale.
- Keep one text size in the plot. Wrap long names or turn bars on their side; never tilt a label.
- Show every observation when there are few: `points` draws them with a thin edge of their own hue. Start bars at zero. Fill bars and areas with `body(color)`. Name lines at their ends.
- Prefer bars to a pie. A ring has six slices at most, the rest "Other".
- Diagrams are flat gray boxes, dark text and thin arrows.
- Fill the width, work at 360 px, never scroll sideways.
- Show values on hover and on keyboard focus. Controls come from Biorouter's row; add none.
- The page is offline and keeps nothing.

Call the helpers on `BioRouterViz` before writing your own axes.

On `BioRouterViz`:
- `figure(host, {key, data, height, select, draw})`: plot area, redrawn at every width. `draw(svg, {width, height, size})` returns marks `[{x, y, r, value, name}]` (or `box: [x1, y1, x2, y2]`) for the reading. `key`: `[{name, color, mark: 'bar' or 'line'}]`. `data`: `{columns, rows}`. `select`: `'xy'` to drag a patch, `'x'` a stretch with a cursor.
- `axes(svg, {width, height, size, x, y, zero, right})`: each axis is `{domain, title, values}` or `{names}`. Returns `{x, y, plot, band}`: `x(v)` and `y(v)` give the pixel of a number, or on a names axis of a name or its index (the middle of its band); `band` is the width of one name. `right` keeps that many pixels beside the plot for words you write past it, such as names at line ends. A word past the svg's edge is moved inside it, and you are told.
- `points(svg, marks)`, `bar(svg, x0, y0, x1, y1, color)`, `region(svg, pathD, color)`, `endLabels(svg, [{name, y, color}], {plot, size})`, `nameMarks(svg, picks, marks, {plot, size, rules, links})`, `rule(svg, x1, y1, x2, y2)`, `write(svg, text, attrs)`
- `colors(names)`, `ramp(0 to 1)`, `diverge(-1 to 1)`, `inkOn(color)`, `body(color)`, `edgeOf(color)`, `lineOf(color)`, `domain(values, fromZero)`, `format(number)`, `measure(text, size)`, `box(values)`, `spread(items, gap, bottom)`, `table({columns, rows})`
- `ask(text)`: from a click, puts an editable question in the person's message box. They decide whether to send it.

This figure takes a look like any kind. Begin with `const look = V.useLook('custom')`, then `look.use('point', items)` for what you draw (item: `{name, group, v: {field: number}}`). Color groups with `look.colors(names)`. For each mark draw what `look.style(type, i, {color, size})` returns. `V.axes`, `V.points`, `V.nameMarks`, `V.rule` and `V.figure` follow the look by themselves.

Example `data`: {"title":"Response rises with dose","html":"<div id=\"plot\"></div>","script":"const V=BioRouterViz,rows=[[1,0.2],[4,0.5],[8,0.9]];V.figure(plot,{draw(svg,s){const a=V.axes(svg,{...s,x:{domain:[0,10],title:'Dose (mg)'},y:{domain:[0,1],title:'Response (Fraction)'}});return V.points(svg,rows.map(([x,y])=>({x:a.x(x),y:a.y(y),color:V.style.series[0],value:y+'',name:x+' mg'})))}})"}

Example of bars: {"title":"Response rises with dose","html":"<div id=\"plot\"></div>","script":"const V=BioRouterViz,names=['Vehicle','2 mg','10 mg'],values=[12,48,83],color=V.colors(['Dose'])[0];V.figure(plot,{draw(svg,s){const a=V.axes(svg,{...s,x:{names},y:{domain:V.domain(values,true),title:'Response (%)'}}),w=a.band*0.35;return names.map((name,i)=>{const x=a.x(name),y=a.y(values[i]);V.bar(svg,x-w,a.y(0),x+w,y,color);return{box:[x-w,y,x+w,a.y(0)],x,y,name,value:values[i]+'%'}})}})"}
