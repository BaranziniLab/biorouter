// The figure worker's vega role (crates/biorouter/src/figure_worker.rs): a Vega-Lite or Vega spec in, compiled,
// parsed in AST mode, run in a headless View (renderer none, expressions run by vega-interpreter, so nothing is
// compiled from a string), and the scenegraph read back as the answer
//   {drawn, receipt, problems, marks, counts, seen}
// Text is measured with the font width table through vega.textMetrics.width, the one hook Vega exports for it.
//
// A plain script that evaluates to a function of the font width table, which returns {start(specText, preview), take()}:
// start begins the figure, the host runs promise jobs and timers until none is left, and take returns the answer as
// JSON text. start runs the figure's first pass itself rather than queueing it: Boa 0.21 panics when a loop limit
// ends a promise job (it cannot make the limit a rejection), so the work that most often reaches the limit (data
// transforms on the first pass) stays out of one, and the limit's own sentence reaches the model. It runs the same in Boa and in Node (scripts/figure-vega-reference.mjs), after shims.js,
// canvas-shim.js, vega, vega-lite and vega-interpreter.
(function (FW) {
  'use strict';
  const g = globalThis;
  const vega = g.vega;
  const vegaLite = g.vegaLite;
  const vegaInterpreter = g.vegaInterpreter;
  // How a receipt opens when nothing was drawn (plot_runner::NOT_DRAWN).
  const NOT_DRAWN = 'This figure could not be drawn.';
  // Boxes kept per mark type, strings kept as seen, and problems kept: the answer stays small.
  const MARKS_UP_TO = 5000;
  const TEXTS_UP_TO = 500;
  const PROBLEMS_UP_TO = 20;
  const PREVIEW_ITEMS_UP_TO = 4000;
  const PREVIEW_SVG_CHARS_UP_TO = 512 * 1024;
  const clip = (value, most) => {
    const s = String(value);
    return s.length > most ? s.slice(0, most - 1) + '…' : s;
  };
  const round = (v) => Math.round(v * 10) / 10;

  // ---- text, measured with the font width table ----------------------------------------------------------------
  const widthOf = (text, size) => {
    let w = 0;
    for (const c of String(text)) w += FW.widths[c] ?? FW.missing;
    return (w * size) / FW.unitsPerEm;
  };
  g.__br_text_width = widthOf;
  const fontSize = (item) => (item.fontSize != null ? +item.fontSize || 0 : 11);
  // Vega's own measure trims the text and shortens it to item.limit with an ellipsis first. Those helpers are not
  // exported, so the same steps are done here, with the table's widths.
  const shorten = (item, text, size) => {
    let limit = +item.limit;
    const width = (t) => widthOf(t, size);
    if (width(text) < limit) return text;
    const ellipsis = item.ellipsis || '…';
    let lo = 0;
    let hi = text.length;
    let mid;
    limit -= width(ellipsis);
    if (item.dir === 'rtl') {
      while (lo < hi) {
        mid = (lo + hi) >>> 1;
        if (width(text.slice(mid)) > limit) lo = mid + 1;
        else hi = mid;
      }
      return ellipsis + text.slice(lo);
    }
    while (lo < hi) {
      mid = 1 + ((lo + hi) >>> 1);
      if (width(text.slice(0, mid)) < limit) lo = mid;
      else hi = mid - 1;
    }
    return text.slice(0, lo) + ellipsis;
  };
  vega.textMetrics.width = (item, text) => {
    const size = fontSize(item);
    let s = text == null ? '' : String(text).trim();
    if (!(size > 0) || !s) return 0;
    if (item.limit > 0) s = shorten(item, s, size);
    return widthOf(s, size);
  };

  // ---- the scenegraph, read back ---------------------------------------------------------------------------------
  // Marks whose items are the points of one shape: one line is one shape, whatever its points.
  const ONE_SHAPE = new Set(['line', 'area', 'trail']);
  const TITLES = new Set(['axis-title', 'legend-title', 'title-text', 'title-subtitle']);
  const textOf = (item) => {
    const t = item.text;
    return (Array.isArray(t) ? t.join(' ') : t == null ? '' : String(t)).trim();
  };
  function readScene(view) {
    // counts: items per mark type and role, every item; marks: the box of each visible item, a text's words last;
    // shapes: what the data marks drew, for the receipt.
    const counts = {};
    const marks = {};
    const shapes = {};
    const texts = new Set();
    const titles = new Set();
    let items = 0;
    const visit = (group, ox, oy) => {
      for (const mark of group.items || []) {
        const role = mark.role || 'mark';
        const key = mark.marktype + (role === 'mark' ? '' : ':' + role);
        counts[key] = (counts[key] || 0) + mark.items.length;
        if (mark.marktype === 'group') {
          for (const it of mark.items) visit(it, ox + (it.x || 0), oy + (it.y || 0));
          continue;
        }
        if (role === 'mark' && mark.items.length) {
          items += mark.items.length;
          shapes[mark.marktype] = (shapes[mark.marktype] || 0) + (ONE_SHAPE.has(mark.marktype) ? 1 : mark.items.length);
        }
        for (const it of mark.items) {
          const b = it.bounds;
          if (it.opacity === 0 || !b || !(b.x2 >= b.x1 && b.y2 >= b.y1)) continue;
          const box = [round(ox + b.x1), round(oy + b.y1), round(ox + b.x2), round(oy + b.y2)];
          if (mark.marktype === 'text') {
            const s = textOf(it);
            if (!s || it.fillOpacity === 0) continue;
            box.push(clip(s, 200));
            if (texts.size < TEXTS_UP_TO) texts.add(clip(s, 200));
            if (TITLES.has(role)) titles.add(clip(s, 200));
          }
          const list = marks[key] || (marks[key] = []);
          if (list.length < MARKS_UP_TO) list.push(box);
        }
      }
    };
    const root = view.scenegraph().root;
    const [ox, oy] = view.origin();
    for (const it of root.items) visit(it, ox + (it.x || 0), oy + (it.y || 0));
    const rb = root.bounds;
    const size = rb && rb.x2 >= rb.x1 ? [Math.round(rb.x2 - rb.x1), Math.round(rb.y2 - rb.y1)] : [0, 0];
    return { counts, marks, shapes, items, size, seen: { texts: [...texts], titles: [...titles] } };
  }

  // ---- the answer -------------------------------------------------------------------------------------------------
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const GUIDES = [['group:axis', 'axis', 'axes'], ['group:legend', 'legend', 'legends'], ['group:title', 'title', 'titles']];
  function answerOf(scene, problems) {
    const error = problems.find((p) => p.level === 'error');
    let receipt;
    if (error) {
      receipt = `${NOT_DRAWN} ${error.kind === 'vega' ? 'Vega reported' : STEPS[error.kind] + ' failed'}: ${error.message}`;
    } else if (!scene.items) {
      receipt = `${NOT_DRAWN} No mark drew anything; check the data and the field names.`;
    } else {
      const drawn = Object.entries(scene.shapes).map(([type, n]) => plural(n, type, type + 's'));
      const guides = GUIDES.filter(([key]) => scene.counts[key]).map(([key, one, many]) => plural(scene.counts[key], one, many));
      receipt = `Drawn in ${scene.size[0]} by ${scene.size[1]} px: ${drawn.join(', ')}${guides.length ? '; ' + guides.join(', ') : ''}.`;
    }
    return {
      drawn: !error && !!scene && scene.items > 0,
      receipt,
      problems,
      marks: scene ? scene.marks : {},
      counts: scene ? scene.counts : {},
      seen: scene ? scene.seen : { texts: [], titles: [] },
    };
  }

  // ---- one figure -------------------------------------------------------------------------------------------------
  const STEPS = {
    read: 'Reading the spec',
    compile: 'Compiling the Vega-Lite spec',
    parse: 'Parsing the Vega spec',
    view: 'Making the view',
    run: 'Running the view',
  };
  // A full Vega spec names Vega's schema; any other spec is Vega-Lite, as vega-embed decides.
  const VEGA_SCHEMA = /\/schema\/vega\/v\d/;
  // Whether any mark uses the label transform, which draws the marks to avoid into a canvas.
  const usesLabels = (marks) =>
    Array.isArray(marks) &&
    marks.some((m) => (Array.isArray(m.transform) && m.transform.some((t) => t && t.type === 'label')) || usesLabels(m.marks));

  async function previewSvg(view, scene) {
    let items = 0;
    for (const key of Object.keys(scene.counts)) {
      // An SVG image renderer may ask its loader to resolve a URL.
      if (key === 'image' || key.startsWith('image:')) return;
      items += scene.counts[key];
    }
    if (items > PREVIEW_ITEMS_UP_TO) return;
    try {
      const svg = await view.toSVG();
      if (typeof svg === 'string' && svg.length <= PREVIEW_SVG_CHARS_UP_TO) return svg;
    } catch {
      // SVG export is optional. Keep the receipt from the original draw.
    }
  }

  async function draw(specText, preview, at) {
    const problems = [];
    const note = (level, kind) => (...said) => {
      if (problems.length < PROBLEMS_UP_TO) {
        problems.push({ level, kind, message: clip(said.map((x) => (x && x.message) || String(x)).join(' '), 300) });
      }
    };
    at.step = 'read';
    const spec = JSON.parse(specText);
    let vg = spec;
    if (!VEGA_SCHEMA.test(String((spec && spec.$schema) || ''))) {
      at.step = 'compile';
      const logger = { level() { return this; }, error: note('error', 'compile'), warn: note('check', 'compile'), info() {}, debug() {} };
      vg = vegaLite.compile(spec, { logger }).spec;
    }
    at.step = 'parse';
    const runtime = vega.parse(vg, null, { ast: true });
    if (usesLabels(vg.marks)) g.__br_install_canvas();
    at.step = 'view';
    const logger = vega.logger(vega.Warn);
    logger.error = note('error', 'vega');
    logger.warn = note('check', 'vega');
    const view = new vega.View(runtime, { renderer: 'none', expr: vegaInterpreter.expressionInterpreter, logger });
    at.step = 'run';
    await view.runAsync();
    at.step = 'read';
    const scene = readScene(view);
    if (!preview) {
      view.finalize();
      return answerOf(scene, problems);
    }
    const answer = answerOf(scene, problems.slice());
    try {
      if (answer.drawn) {
        const svg = await previewSvg(view, scene);
        if (svg) answer.preview_svg = svg;
      }
      return answer;
    } finally {
      view.finalize();
    }
  }

  // A failure thrown at `step`. An engine's own error (a TypeError, a RangeError) words its message in the engine's
  // own way, so only its name is kept, which reads the same in every engine; Vega's and Vega-Lite's errors are plain
  // Errors in the libraries' own words.
  function failed(step, e) {
    const engine = e !== null && typeof e === 'object' && typeof e.name === 'string' && e.name !== 'Error';
    const message = engine ? `${e.name}` : clip((e && e.message) || e, 300);
    return answerOf(null, [{ level: 'error', kind: step, message }]);
  }

  let result = null;
  function start(specText, preview = false) {
    result = null;
    const at = { step: 'read' };
    draw(specText, preview, at).then(
      (answer) => { result = answer; },
      (e) => { result = failed(at.step, e); },
    );
  }
  function take() {
    return JSON.stringify(result || failed('run', 'The view did not finish running.'));
  }
  return { start, take };
})
