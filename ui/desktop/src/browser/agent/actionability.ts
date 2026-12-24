import { PROTECTED_FIELD_WORLD } from './protectedField';

/**
 * The checks every agent action runs before it touches a page (BB-13), as pure decisions, and
 * the in-page functions that gather their inputs.
 *
 * The rule is agent-browser's most useful trait: an action fails with a reason rather than
 * reporting a success that did not happen. A hidden, disabled, unstable or covered element is
 * refused and the reason names what is in the way.
 *
 * The functions below that are written as source strings run in the page through
 * `Runtime.callFunctionOn` in an isolated world, so the page's own script cannot replace the
 * DOM methods they call.
 */

export type Box = { x: number; y: number; width: number; height: number };

export type ElementFacts = {
  connected: boolean;
  tag: string;
  visibility: string;
  display: string;
  disabled: boolean;
  /** The nearest `<a href>` at or above the element: its resolved address. */
  href: string | null;
  download: boolean;
  type: string;
  editable: boolean;
  readOnly: boolean;
  role: string;
  /** The page's own address when the facts were read, to tell a fragment link from navigation. */
  pageUrl: string;
};

/**
 * Collected in the page. `this` is the element (or a text node inside one).
 */
export const ELEMENT_FACTS_FUNCTION = `function () {
  const el = this && this.nodeType === 1 ? this : this && this.parentElement;
  if (!el) return { connected: false, tag: '', visibility: 'hidden', display: 'none', disabled: false, href: null, download: false, type: '', editable: false, readOnly: false, role: '', pageUrl: location.href };
  const style = getComputedStyle(el);
  const tag = el.tagName.toLowerCase();
  const formControl = /^(button|input|select|textarea|option|optgroup|fieldset)$/.test(tag);
  const disabled = (formControl && (el.disabled === true || !!el.closest('fieldset[disabled]')))
    || el.getAttribute('aria-disabled') === 'true';
  const anchor = el.closest('a[href], area[href]');
  return {
    connected: el.isConnected,
    tag,
    visibility: style.visibility,
    display: style.display,
    disabled,
    href: anchor ? anchor.href : null,
    download: anchor ? anchor.hasAttribute('download') : false,
    type: (el.getAttribute('type') || '').toLowerCase(),
    editable: el.isContentEditable === true,
    readOnly: el.readOnly === true,
    role: (el.getAttribute('role') || '').toLowerCase(),
    pageUrl: location.href,
  };
}`;

/** Two boxes read two animation frames apart, to see that an element is not moving. */
export const STABLE_BOX_FUNCTION = `function () {
  const el = this && this.nodeType === 1 ? this : this && this.parentElement;
  if (!el) return null;
  const read = () => { const r = el.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; };
  const first = read();
  return new Promise((resolve) => {
    let done = false;
    const finish = () => { if (done) return; done = true; resolve({ first, second: read() }); };
    requestAnimationFrame(() => requestAnimationFrame(finish));
    // A hidden or throttled page may never run animation frames.
    setTimeout(finish, 120);
  });
}`;

/** Whether `this` (the target) is, or contains, the node that was hit, across shadow roots. */
export const CONTAINS_FUNCTION = `function (hit) {
  let node = hit;
  while (node) {
    if (node === this) return true;
    node = node.parentNode || (node instanceof ShadowRoot ? node.host : null);
  }
  return false;
}`;

/**
 * For the functions here that name a thing by its words. `wordsOf` is the text of an element, and
 * nothing for a field, or inside a protected one: that text is what the field holds, not what it is
 * called. `without` leaves what the protected fields hold out of texts, on one line each. It comes
 * before a text is cut to its first words, because half a value is found by no rule.
 */
export const NAMING = `const isField = (el) => el.matches('input,textarea,select,[role="textbox"],[role="searchbox"],[role="spinbutton"]') || (el.isContentEditable === true && !(el.parentElement && el.parentElement.isContentEditable));
  const wordsOf = (el) => isField(el) || ${PROTECTED_FIELD_WORLD}.check(el) ? '' : el.textContent;
  const without = (texts, near, max) => ${PROTECTED_FIELD_WORLD}.hide(texts.map((text) => String(text || '').replace(/\\s+/g, ' ').trim()), near, max);`;

/**
 * A short description of what covers the target: `[dialog] "Alert" ("The value is out of range.")`.
 * A dialog says its first sentence. When the cover is only the grey sheet a page draws behind a
 * dialog, the open dialog is named instead, because that is what has to be answered.
 */
export const DESCRIBE_COVER_FUNCTION = `function () {
  const start = this && this.nodeType === 1 ? this : this && this.parentElement;
  if (!start) return 'something';
  ${NAMING}
  const DIALOG = 'dialog[open],[role=dialog],[role=alertdialog],[aria-modal=true]';
  const clean = (text, max) => text.replace(/"/g, "'").slice(0, max);
  const shown = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== 'hidden'; };
  const titleOf = (el) => {
    const by = (el.getAttribute('aria-labelledby') || '').split(/\\s+/).map((id) => id && el.ownerDocument.getElementById(id)).find(Boolean);
    return el.getAttribute('aria-label') || (by && wordsOf(by)) || el.getAttribute('title');
  };
  const words = (el) => {
    let out = '';
    const visit = (node) => {
      if (out.length > 400) return;
      if (node.nodeType === 3) { out += ' ' + node.data; return; }
      if (node.nodeType !== 1 || /^(SCRIPT|STYLE|BUTTON|SELECT|TEXTAREA|INPUT)$/.test(node.tagName) || node.isContentEditable) return;
      for (const child of node.childNodes) visit(child);
    };
    visit(el);
    return out;
  };
  let dialog = start.closest(DIALOG);
  const named = dialog || start.closest('[role],button,a,[aria-label]');
  if (!named) dialog = Array.from(document.querySelectorAll(DIALOG)).filter(shown).pop() || null;
  if (dialog) {
    let [title, said] = without([titleOf(dialog), words(dialog)]);
    title = clean(title, 60);
    if (title && said.replace(/"/g, "'").startsWith(title)) said = said.slice(title.length).trim();
    const first = clean((said.match(/^.*?[.!?](?=\\s|$)/) || [said])[0], 160);
    return '[dialog]' + (title ? ' "' + title + '"' : '') + (first ? ' ("' + first + '")' : '');
  }
  const cover = named || start.closest('[id]') || start;
  const role = cover.getAttribute('role') || cover.tagName.toLowerCase();
  const label = clean(without([cover.getAttribute('aria-label') || cover.getAttribute('title') || wordsOf(cover) || cover.id])[0], 60);
  return label ? '[' + role + '] "' + label + '"' : '[' + role + ']';
}`;

export type ActionCheck = { ok: true } | { ok: false; reason: string };

/** Visible and enabled (BB-13 step 5). `needsEnabled` is false for a hover. */
export function checkElement(
  facts: ElementFacts,
  box: Box | null,
  needsEnabled: boolean,
  label: string
): ActionCheck {
  if (!facts.connected) {
    return { ok: false, reason: `${label} is no longer on the page. Take a new browser_snapshot.` };
  }
  if (
    facts.display === 'none' ||
    facts.visibility === 'hidden' ||
    facts.visibility === 'collapse'
  ) {
    return { ok: false, reason: `${label} is hidden, so it cannot be used.` };
  }
  if (!box || box.width <= 0 || box.height <= 0) {
    return { ok: false, reason: `${label} has no size on the page (it is hidden or collapsed).` };
  }
  if (needsEnabled && facts.disabled) {
    return { ok: false, reason: `${label} is disabled.` };
  }
  return { ok: true };
}

/** The element did not move between two frames (BB-13 step 5, "stable"). */
export function isStable(first: Box | null, second: Box | null): boolean {
  if (!first || !second) return false;
  const close = (a: number, b: number) => Math.abs(a - b) < 1;
  return (
    close(first.x, second.x) &&
    close(first.y, second.y) &&
    close(first.width, second.width) &&
    close(first.height, second.height)
  );
}

/** The part of the first quad inside the viewport that is at least a pixel each way. */
function visibleBox(
  quads: number[][],
  viewport: { width: number; height: number }
): { minX: number; maxX: number; minY: number; maxY: number } | null {
  for (const quad of quads) {
    if (quad.length < 8) continue;
    const xs = [quad[0], quad[2], quad[4], quad[6]];
    const ys = [quad[1], quad[3], quad[5], quad[7]];
    const minX = Math.max(0, Math.min(...xs));
    const maxX = Math.min(viewport.width, Math.max(...xs));
    const minY = Math.max(0, Math.min(...ys));
    const maxY = Math.min(viewport.height, Math.max(...ys));
    if (maxX - minX < 1 || maxY - minY < 1) continue;
    return { minX, maxX, minY, maxY };
  }
  return null;
}

/** The point an action aims at: the centre of the first quad, inside the viewport. */
export function clickPoint(
  quads: number[][],
  viewport: { width: number; height: number }
): { x: number; y: number } | null {
  const box = visibleBox(quads, viewport);
  return box ? { x: (box.minX + box.maxX) / 2, y: (box.minY + box.maxY) / 2 } : null;
}

/**
 * Where a drag drops on its destination (AD-17): inside the destination's visible part, a
 * quarter of its size past the centre in the main direction of travel. A person moving an item
 * onto another goes past its middle, and a sortable that inserts before or after by halves
 * (jQuery UI's default tolerance, and most hand-written lists) then puts the item on the far
 * side, where it was taken; a drop zone gets a point well inside it. `from` is where the drag
 * starts, in the same coordinates as the quads.
 */
export function dropPointIn(
  quads: number[][],
  viewport: { width: number; height: number },
  from: { x: number; y: number }
): { x: number; y: number } | null {
  const box = visibleBox(quads, viewport);
  if (!box) return null;
  const x = (box.minX + box.maxX) / 2;
  const y = (box.minY + box.maxY) / 2;
  const dx = x - from.x;
  const dy = y - from.y;
  if (Math.abs(dx) < 1 && Math.abs(dy) < 1) return { x, y };
  if (Math.abs(dy) >= Math.abs(dx)) {
    return { x, y: y + (Math.sign(dy) * (box.maxY - box.minY)) / 4 };
  }
  return { x: x + (Math.sign(dx) * (box.maxX - box.minX)) / 4, y };
}

export function boxOfQuads(quads: number[][]): Box | null {
  const quad = quads.find((candidate) => candidate.length >= 8);
  if (!quad) return null;
  const xs = [quad[0], quad[2], quad[4], quad[6]];
  const ys = [quad[1], quad[3], quad[5], quad[7]];
  return {
    x: Math.min(...xs),
    y: Math.min(...ys),
    width: Math.max(...xs) - Math.min(...xs),
    height: Math.max(...ys) - Math.min(...ys),
  };
}

/**
 * A click the observe grant covers (BB-17): following a plain link to another http(s) page of
 * the page's own origin. A link that leaves the origin (a page that injected instructions could
 * aim the agent at its own server), a link that downloads, a fragment link to the same page
 * (usually a script's button in disguise), and everything that is not a link need the act grant.
 */
export function isPlainLinkClick(
  facts: Pick<ElementFacts, 'href' | 'download' | 'pageUrl'>
): boolean {
  if (!facts.href || facts.download) return false;
  let target: URL;
  let page: URL;
  try {
    target = new URL(facts.href);
    page = new URL(facts.pageUrl);
  } catch {
    return false;
  }
  if (target.protocol !== 'http:' && target.protocol !== 'https:') return false;
  if (target.username || target.password) return false;
  if (target.origin !== page.origin) return false;
  const sameDocument = target.pathname === page.pathname && target.search === page.search;
  return !sameDocument;
}

/**
 * Finds the one visible element a `browser_drag` locator names (AD-17), in the main document
 * and the open shadow roots under it, never inside a frame. Runs in the isolated world through
 * `Runtime.callFunctionOn` with the locator as arguments, so nothing the model wrote becomes
 * script. Returns the element, or a JSON string saying why there is not exactly one:
 * `{ problem, count, hidden, near, frames? }`, `near` naming up to five places the matches are
 * in and `frames`, when nothing visible matched, how many visible frames the page has, whose
 * content no locator reaches.
 *
 * - `selector`: `querySelectorAll` in each root.
 * - `text`: the smallest element whose whole text is the given text (case and spacing
 *   ignored); if none, the elements holding a piece of text that contains it. `scope`, a CSS
 *   selector, keeps only matches inside one of its visible elements.
 */
export const LOCATE_FUNCTION = `function (kind, value, scope) {
  const SKIP = /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD|TITLE)$/;
  const norm = (s) => String(s || '').replace(/\\s+/g, ' ').trim().toLowerCase();
  const visible = (el) => {
    if (!el.isConnected) return false;
    if (typeof el.checkVisibility === 'function' && !el.checkVisibility({ visibilityProperty: true, checkVisibilityCSS: true })) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const roots = [];
  const addRoots = (root) => { roots.push(root); for (const el of root.querySelectorAll('*')) if (el.shadowRoot) addRoots(el.shadowRoot); };
  addRoots(document);
  const queryAll = (selector) => { const out = []; for (const root of roots) for (const el of root.querySelectorAll(selector)) out.push(el); return out; };
  const near = (els) => {
    const out = [];
    for (const el of els) {
      let at = el.parentElement;
      while (at && !at.id) at = at.parentElement;
      const name = at && at.id ? '#' + CSS.escape(at.id).slice(0, 40) : el.tagName.toLowerCase();
      if (!out.includes(name)) out.push(name);
      if (out.length >= 5) break;
    }
    return out;
  };
  const withFrames = (out) => { const count = queryAll('iframe, frame, object, embed').filter(visible).length; if (count) out.frames = count; return JSON.stringify(out); };
  const report = (problem, all, shown) => { const out = { problem, count: shown.length, hidden: all.length - shown.length, near: near(shown.length ? shown : []) }; return shown.length ? JSON.stringify(out) : withFrames(out); };
  if (kind === 'selector') {
    let all;
    try { all = queryAll(value); } catch (e) { return JSON.stringify({ problem: 'syntax', count: 0, hidden: 0, near: [] }); }
    const shown = all.filter(visible);
    return shown.length === 1 ? shown[0] : report(shown.length ? 'several' : 'none', all, shown);
  }
  let scopes = null;
  if (scope) {
    let all;
    try { all = queryAll(scope); } catch (e) { return JSON.stringify({ problem: 'scope-syntax', count: 0, hidden: 0, near: [] }); }
    scopes = new Set(all.filter(visible));
    if (scopes.size === 0) return withFrames({ problem: 'scope-none', count: 0, hidden: all.length, near: [] });
  }
  const inScope = (node) => {
    if (!scopes) return true;
    for (let at = node; at; at = at.parentNode || (at instanceof ShadowRoot ? at.host : null)) if (scopes.has(at)) return true;
    return false;
  };
  const needle = norm(value);
  const exact = new Set();
  const partial = new Set();
  for (const root of roots) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let t = walker.nextNode(); t; t = walker.nextNode()) {
      const parent = t.parentElement;
      if (!parent || SKIP.test(parent.tagName) || !inScope(t)) continue;
      const text = norm(t.data);
      if (!text) continue;
      if (text.includes(needle)) partial.add(parent);
      if (needle.includes(text)) {
        for (let el = parent, depth = 0; el && depth < 8; el = el.parentElement, depth += 1) {
          const whole = norm(el.textContent);
          if (whole === needle) { exact.add(el); break; }
          if (whole.length > needle.length) break;
        }
      }
    }
  }
  const all = exact.size ? [...exact] : [...partial];
  const shown = all.filter(visible);
  if (shown.length === 1) return shown[0];
  if (shown.length === 0 && exact.size) {
    const loose = [...partial].filter(visible);
    if (loose.length === 1) return loose[0];
    if (loose.length > 1) return report('several', [...partial], loose);
  }
  return report(shown.length ? 'several' : 'none', all, shown);
}`;

/**
 * Whether the page shows a text: 'yes', 'no', or 'held' when it is found only where the page draws
 * what a protected field holds. A model that could tell that from 'no' could ask for a password
 * one character at a time. `loose` compares as a text locator does, without case.
 *
 * The page is read once as it is and once without what the fields hold, line breaks and capitals of
 * a style sheet included. A text that only the first reading has is held. One that neither has is
 * shown by something else, a list marker or a style, and is looked up in the browser's own text.
 */
export const PAGE_SHOWS_FUNCTION = `function (wanted, loose) {
  const norm = (s) => { const line = String(s || '').replace(/\\s+/g, ' ').trim(); return loose ? line.toLowerCase() : line; };
  const body = document.body;
  const needle = norm(wanted);
  const shown = (text) => norm(text).includes(needle);
  if (!body || !(shown(body.innerText) || (loose && shown(body.textContent)))) return 'no';
  const rule = ${PROTECTED_FIELD_WORLD};
  const drawn = new Set(rule.drawn().nodes);
  if (drawn.size === 0) return 'yes';
  const hide = rule.hider();
  const CASE = {
    uppercase: (s) => s.toUpperCase(),
    lowercase: (s) => s.toLowerCase(),
    capitalize: (s) => s.replace(/(^|[^\\p{L}\\p{N}'\u2019])(\\p{L})/gu, (all, before, first) => before + first.toUpperCase()),
  };
  let asItIs = '';
  let without = '';
  const both = (text) => { asItIs += text; without += text; };
  let last = null;
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeType === 1) { if (node.localName === 'br') both(' '); continue; }
    const parent = node.parentElement;
    if (!parent || /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE)$/.test(parent.tagName)) continue;
    if (!loose && parent.checkVisibility && !parent.checkVisibility({ visibilityProperty: true })) continue;
    let block = parent;
    while (block !== body && getComputedStyle(block).display === 'inline') block = block.parentElement;
    if (last && block !== last) both(' ');
    last = block;
    const cased = CASE[getComputedStyle(parent).textTransform] || ((s) => s);
    asItIs += cased(node.data);
    without += cased(drawn.has(node) ? hide(node.data, node) : node.data);
  }
  if (shown(without)) return 'yes';
  return !shown(asItIs) && shown(rule.hide([body.innerText])[0]) ? 'yes' : 'held';
}`;

/**
 * A short label for an element a locator found: `[listitem] "Item 1"`. The browser names a field
 * better than its own markup does, so a field has no name here and the caller asks the browser.
 */
export const DESCRIBE_TARGET_FUNCTION = `function () {
  const el = this;
  ${NAMING}
  const implicit = { li: 'listitem', a: el.hasAttribute('href') ? 'link' : 'a', button: 'button', img: 'img', tr: 'row', td: 'cell', th: 'columnheader', h1: 'heading', h2: 'heading', h3: 'heading', h4: 'heading', h5: 'heading', h6: 'heading', input: 'textbox', textarea: 'textbox', select: 'combobox', ul: 'list', ol: 'list', table: 'table', section: 'region', article: 'article' };
  const tag = el.tagName.toLowerCase();
  const role = (el.getAttribute('role') || implicit[tag] || tag).toLowerCase().slice(0, 40);
  const field = isField(el);
  const name = field ? '' : without([el.getAttribute('aria-label') || el.getAttribute('alt') || wordsOf(el)], [true], [80])[0];
  return { role, name, field };
}`;

/** Inputs whose value is chosen, not typed: `browser_fill` sets them directly. */
export const SET_VALUE_INPUT_TYPES: ReadonlySet<string> = new Set([
  'date',
  'datetime-local',
  'month',
  'week',
  'time',
  'color',
  'range',
]);

/** Inputs `browser_fill` cannot fill. */
export const UNFILLABLE_INPUT_TYPES: ReadonlySet<string> = new Set([
  'checkbox',
  'radio',
  'file',
  'submit',
  'button',
  'reset',
  'image',
  'hidden',
]);
