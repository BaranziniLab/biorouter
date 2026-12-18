// What a plain Boa context lacks and Vega or Vega-Lite reach for, loaded before the libraries by the figure
// worker's vega role (crates/biorouter/src/figure_worker.rs). Each one is defined only when the engine has none,
// so Node, which has some of them, keeps its own (scripts/figure-vega-reference.mjs loads this file too).
(function () {
  'use strict';
  const g = globalThis;
  if (typeof g.console === 'undefined') {
    const quiet = () => {};
    g.console = { log: quiet, info: quiet, warn: quiet, error: quiet, debug: quiet };
  }
  if (typeof g.performance === 'undefined') g.performance = { now: () => Date.now() };

  // Timers run only when the host asks: __br_run_timer() runs the earliest one and says whether it ran one. They
  // keep a clock of their own, which moves to each timer's time as it runs, so their order is the same in every
  // engine and on every machine. An interval runs once: a dry run reads one state of the figure.
  const timers = [];
  let clock = 0;
  let next = 1;
  if (typeof g.setTimeout === 'undefined') {
    g.setTimeout = (fn, ms, ...args) => {
      const id = next++;
      timers.push({ id, fn, args, at: clock + Math.max(0, Number(ms) || 0) });
      return id;
    };
    g.clearTimeout = (id) => {
      const i = timers.findIndex((t) => t.id === id);
      if (i >= 0) timers.splice(i, 1);
    };
    g.setInterval = g.setTimeout;
    g.clearInterval = g.clearTimeout;
  }
  g.__br_run_timer = () => {
    if (!timers.length) return false;
    timers.sort((a, b) => a.at - b.at || a.id - b.id);
    const t = timers.shift();
    clock = t.at;
    if (typeof t.fn === 'function') t.fn(...t.args);
    return true;
  };

  // Vega-Lite copies specs with structuredClone. A copy of the values a spec can hold: plain objects, arrays,
  // dates, maps, sets, regular expressions and typed arrays, cycles kept.
  if (typeof g.structuredClone === 'undefined') {
    g.structuredClone = (value) => {
      const seen = new Map();
      const copy = (v) => {
        if (v === null || typeof v !== 'object') {
          if (typeof v === 'function' || typeof v === 'symbol') throw new TypeError('structuredClone cannot copy a ' + typeof v);
          return v;
        }
        if (seen.has(v)) return seen.get(v);
        let out;
        if (Array.isArray(v)) {
          out = [];
          seen.set(v, out);
          for (let i = 0; i < v.length; i++) out[i] = copy(v[i]);
          return out;
        }
        if (v instanceof Date) return new Date(v.getTime());
        if (v instanceof RegExp) return new RegExp(v.source, v.flags);
        if (v instanceof Map) {
          out = new Map();
          seen.set(v, out);
          for (const [k, x] of v) out.set(copy(k), copy(x));
          return out;
        }
        if (v instanceof Set) {
          out = new Set();
          seen.set(v, out);
          for (const x of v) out.add(copy(x));
          return out;
        }
        if (ArrayBuffer.isView(v)) return v.slice();
        out = {};
        seen.set(v, out);
        for (const k of Object.keys(v)) out[k] = copy(v[k]);
        return out;
      };
      return copy(value);
    };
  }

  // Annex B, which this Boa is built without: Vega and Vega-Lite call String.prototype.substr, and Vega-Lite's
  // title signal calls escape().
  if (typeof String.prototype.substr !== 'function') {
    Object.defineProperty(String.prototype, 'substr', {
      value: function substr(start, length) {
        const s = String(this);
        const n = s.length;
        let a = Math.trunc(Number(start)) || 0;
        if (a < 0) a = Math.max(n + a, 0);
        const len = length === undefined ? n - a : Math.trunc(Number(length)) || 0;
        return len <= 0 ? '' : s.slice(a, Math.min(a + len, n));
      },
      writable: true,
      configurable: true,
      enumerable: false,
    });
  }
  if (typeof g.escape !== 'function') {
    const keep = /[A-Za-z0-9@*_+\-./]/;
    const hex = (c, n) => c.toString(16).toUpperCase().padStart(n, '0');
    g.escape = (value) => {
      const s = String(value);
      let out = '';
      for (let i = 0; i < s.length; i++) {
        const c = s.charCodeAt(i);
        out += keep.test(s[i]) ? s[i] : c < 256 ? '%' + hex(c, 2) : '%u' + hex(c, 4);
      }
      return out;
    };
  }
})();
