/// <reference lib="es2021.weakref" />
import {
  PROTECTED_WORDS,
  protectedWordRule,
  type Asked,
  type FormFacts,
  type FormVerdict,
  type WordRule,
} from './protectedWords';

export { PROTECTED_WORDS, protectedWordRule, type WordRule };

/**
 * The one rule for a field the agent may never type into, read or picture (BB-13): a password, a
 * one time code, a payment card value, an API key, or text the page itself masks.
 *
 * Typing, filling, pressing, choosing, dragging, snapshots and pictures all ask it. It runs in the
 * page, in Biorouter's isolated world, from `protectedWordRule` (`protectedWords.ts`: what words
 * and forms mean) and `protectedFieldWorld` below (what the page holds), both embedded with
 * `toString()`, so neither may use anything outside its own body.
 *
 * It asks what kind of form the field stands in first, and what its words say second:
 *
 * 1. Signs that decide by themselves, in any form: a password input, now or earlier in this
 *    document; `autocomplete` for the current password, a one time code or a card; text the page
 *    masks; a show or hide control that belongs to the box.
 * 2. A form that signs a person in, one that checks a code and one that takes a payment FAIL
 *    CLOSED: every box is protected unless it is plainly something else ("Email", "City").
 * 3. Every other form is a data form and is quiet: a box is protected when the name a person reads
 *    asks for a secret. A variable name counts only where there is no such name.
 *
 * `new-password` proves nothing. Research forms put it on every text box to stop the browser
 * filling it in (REDCap does).
 *
 * Nothing the model, the page or a tool argument says turns it off, and the chat's privacy tier is
 * not an input. What it cannot see: a page that draws a secret as plain text from the start under
 * a harmless label, and a label in a language `words.json` does not have, in a data form.
 */

export type ProtectedKind = 'password' | 'code' | 'card' | 'key' | 'masked';

/** Why a field is protected. Never page text. */
export type ProtectedReason =
  | 'password-input'
  | 'was-password'
  | 'masked-text'
  | 'autocomplete-code'
  | 'autocomplete-card'
  | 'autocomplete-password'
  | 'says'
  | 'beside-card'
  | 'split-code'
  | 'show-control'
  | 'sign-in'
  | 'verify-step'
  | 'payment-form';

export type ProtectedField = {
  kind: ProtectedKind;
  reason: ProtectedReason;
  /** Whether it holds nothing. The value itself, and how long it is, never leave the page. */
  empty: boolean;
};

/** What Biorouter's isolated world keeps about a document's protected fields. */
export type ProtectedFieldWorld = {
  /**
   * The verdict for one element, or null when it is an ordinary field (or not a field). `name` is
   * the browser's own name for it, where the caller has the accessibility tree.
   */
  check(target: unknown, name?: string): ProtectedField | null;
  /** Every protected element of the document and its open shadow roots, with its verdict. */
  scan(): { elements: Element[]; fields: ProtectedField[] };
  /**
   * The text nodes and boxes where the page itself draws what a protected field holds. `says` is
   * what to read there instead: null for a text that only has the value in it, which `hide` cuts.
   */
  drawn(): { nodes: Node[]; says: Array<string | null> };
  /** Remember an element as one that has held a password (a node found another way). */
  mark(target: unknown): boolean;
  /** The elements this world remembers, to be marked in another world of the same document. */
  remembered(): Element[];
  /**
   * The same texts without what a protected field of this document holds: a tree row, a link or a
   * heading around a field carries its value in its own name. `near` says which texts belong to
   * something around such a field. The values themselves never leave this function.
   *
   * `max` is how long each may be. A text to be cut comes here whole: the rule finds a value, not
   * the first half of one.
   */
  hide(texts: string[], near?: boolean[], max?: Array<number | null>): string[];
  /**
   * The same for text read piece by piece: `at` is the element it comes from, so that what stands
   * in the form of such a field is read as beside it.
   */
  hider(): (text: string, at?: Node | null) => string;
};

/**
 * Installs the rule in the world it runs in, once per document, and answers it. Self-contained:
 * embedded in the page with `toString()`, with `protectedWordRule`'s answer passed in.
 *
 * From then on it watches for password inputs, because a "show password" button turns one into a
 * plain text input. It keeps which elements they were, never what they hold, in this isolated
 * world, where the page's own script can neither see nor change it. A new document forgets it all.
 */
export function protectedFieldWorld(
  rule: WordRule,
  view: Window & typeof globalThis = globalThis as unknown as Window & typeof globalThis
): ProtectedFieldWorld {
  const { document } = view;
  const KEY = Symbol.for('biorouter.protectedFields');
  const store = view as unknown as Record<symbol, unknown>;
  const known = store[KEY] as { document: Document; api: ProtectedFieldWorld } | undefined;
  if (known && known.document === document) return known.api;

  type Print = {
    name: string;
    id: string;
    label: string;
    form: WeakRef<Element> | null;
    of: WeakRef<Element> | null;
  };
  const DATE_TYPES = new Set(['date', 'time', 'datetime-local', 'month', 'week', 'color', 'range']);
  const NOT_TYPED = new Set(['checkbox', 'radio', 'file', 'button', 'submit', 'reset', 'image']);
  const EDITABLE =
    '[contenteditable]:not([contenteditable="false" i]),[role="textbox"],[role="searchbox"],[role="spinbutton"]';
  // The tokens that say what a field is for, which a page also puts on an element of its own.
  const NAMED =
    '[autocomplete~="one-time-code" i],[autocomplete~="current-password" i],[autocomplete*="cc-" i]';
  const FIELDS = `input,textarea,select,${EDITABLE},:is(${NAMED}):not(form)`;
  const TEXT_FIELDS =
    'input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([type=button]):not([type=submit]):not([type=reset]):not([type=image]):not([type=file]),textarea';
  const BUTTONS = 'button,input[type=submit],input[type=button],[role="button"]';
  const HEADINGS = 'h1,h2,h3,h4,h5,h6,legend,[role="heading"]';
  const marked = new WeakMap<Element, 'password' | 'masked'>();
  const passwords: Array<WeakRef<Element>> = [];
  const prints: Print[] = [];
  /** The label each of them had when it was protected as a password box. */
  const askedAs = new WeakMap<Element, string>();
  const observed = new WeakSet<Node>();
  /** Protected fields asked about one by one: a scan does not reach into a closed shadow root. */
  const asked: Array<WeakRef<Element>> = [];
  /** The browser's own names for fields, each with the words the page had for it then. */
  const named = new WeakMap<Element, { name: string; words: string }>();
  /** The page has a shadow root: only then is there more to a form than its own tree. */
  let shadows = false;
  /** Password inputs taken out of the page in the last two seconds. */
  type Gone = {
    el: Element;
    from: Node;
    /** It was the only text box in what was taken out. */
    alone: boolean;
    at: number;
  };
  let gone: Gone[] = [];

  const attr = (el: Element, name: string) => el.getAttribute(name) || '';
  const typeOf = (el: Element) =>
    el.localName === 'input' ? attr(el, 'type').trim().toLowerCase() : '';
  const isPassword = (el: Element) => el.localName === 'input' && typeOf(el) === 'password';
  const tokensIn = (el: Element | null | undefined) =>
    el ? attr(el, 'autocomplete').toLowerCase().split(/\s+/).filter(Boolean) : [];
  /** Its own tokens, and the ones on the component that holds it. */
  const tokensOf = (el: Element) => {
    const root = el.getRootNode() as ShadowRoot;
    return [
      ...tokensIn(el),
      ...tokensIn(el.parentElement && el.parentElement.closest(`:is(${NAMED}):not(form)`)),
      ...tokensIn(root && root.host),
    ];
  };
  const squeeze = (text: string) => text.replace(/\s+/g, ' ').trim();
  const isTextField = (el: Element) => {
    if (el.localName === 'textarea') return true;
    if (el.localName !== 'input') return false;
    const type = typeOf(el);
    return !NOT_TYPED.has(type) && !DATE_TYPES.has(type) && type !== 'hidden';
  };
  /** The parent across a shadow root. */
  const up = (node: Node): Element | null => {
    const parent = node.parentNode as (Node & { host?: Element }) | null;
    if (!parent) return null;
    if (parent.nodeType === 1) return parent as Element;
    return parent.nodeType === 11 ? parent.host || null : null;
  };

  /** Stands before the text a line is looked up for. */
  const HERE = '\u0001';
  /**
   * Words of a node without the controls inside it, or what `skip` holds; at most `max` long. With
   * `mark`, a text in it, the line that has it starts there with `HERE`.
   */
  const textOf = (node: Node | null, max = 300, skip?: Set<Node>, mark?: Node): string => {
    let out = '';
    const visit = (at: Node) => {
      if (out.length >= max) return;
      if (at.nodeType === 3) {
        out += `${at === mark ? HERE : ''} ${(at as Text).data.slice(0, max)}`;
        return;
      }
      if (at.nodeType !== 1) return;
      const el = at as Element;
      if (
        /^(script|style|template|noscript|select|textarea|button|input|svg|datalist)$/.test(
          el.localName
        ) ||
        el.hasAttribute('contenteditable') ||
        (skip && (skip.has(el) || el.localName === 'label'))
      )
        return;
      const slotted =
        el.localName === 'slot' ? (el as HTMLSlotElement).assignedNodes({ flatten: true }) : [];
      if (slotted.length > 0) return slotted.forEach(visit);
      for (let child = el.firstChild; child; child = child.nextSibling) visit(child);
      if (/^(p|div|li|tr|h[1-6]|label|legend|br|section)$/.test(el.localName)) out += '\n';
    };
    if (node) visit(node);
    return out
      .slice(0, max)
      .replace(/[^\S\n]+/g, ' ')
      .replace(/\s*\n\s*/g, '\n')
      .trim();
  };

  /**
   * What a person reads for a label: its text, else the name of the picture in it, else what the
   * style sheet writes in it.
   */
  const nameOf = (node: Element | null): string => {
    const text = textOf(node);
    if (text || !node) return text;
    const pictures = [...node.querySelectorAll('[aria-label],[alt],svg title')].map((el) =>
      squeeze(
        attr(el, 'aria-label') || attr(el, 'alt') || (el.closest('svg') && el.textContent) || ''
      )
    );
    const written = ['::before', '::after'].map((part) => {
      const { content } = view.getComputedStyle(node, part);
      return /^"/.test(content || '') ? content.replace(/\\?"/g, '') : '';
    });
    return [...pictures, ...written].filter(Boolean).join(' ');
  };

  type Form = FormVerdict & { passwords: number };
  /** What was read for one question. `<label for>` is one table: `el.labels` walks the page. */
  type Look = {
    words: Map<Element, Words>;
    labels: Map<Node, Map<string, Element[]>>;
    /** Table cells that are the label of a box: not a sentence of the form. */
    cells: Set<Node>;
    /** What stands before a box with a star, a rule or a line of help between them. */
    beside: Map<Element, string>;
    forms: Map<Node, Form>;
    /**
     * The text boxes in an element, whether it has a button, whether a person sees it. Every box of
     * a form asks this of the same few elements around it: read each time, a form of 1,500 boxes in
     * one element took 1,500 walks through all of them.
     */
    boxes: Map<Element, Element[]>;
    buttons: Map<Element, boolean>;
    shown: Map<Element, boolean>;
  };
  const newLook = (): Look => ({
    words: new Map(),
    labels: new Map(),
    cells: new Set(),
    beside: new Map(),
    forms: new Map(),
    boxes: new Map(),
    buttons: new Map(),
    shown: new Map(),
  });
  /** Reads it the first time only. A look lasts for one question, in which no page can change. */
  const once = <T>(known: Map<Element, T>, el: Element, read: () => T): T => {
    let found = known.get(el);
    if (found === undefined) known.set(el, (found = read()));
    return found;
  };
  const boxesUnder = (el: Element, look: Look) =>
    once(look.boxes, el, () => [...el.querySelectorAll(TEXT_FIELDS)]);

  const labelsFor = (el: Element, look: Look): Element[] => {
    const root = el.getRootNode() as Document | ShadowRoot;
    let table = look.labels.get(root);
    if (!table) {
      table = new Map();
      if (typeof root.querySelectorAll === 'function') {
        for (const label of root.querySelectorAll('label[for]')) {
          const id = attr(label, 'for');
          const list = table.get(id);
          if (list) list.push(label);
          else table.set(id, [label]);
        }
      }
      look.labels.set(root, table);
    }
    const out = el.id ? [...(table.get(el.id) || [])] : [];
    const around = el.closest('label');
    if (around && !out.includes(around)) out.push(around);
    return out;
  };

  const byIds = (el: Element, name: string): string[] => {
    const root = el.getRootNode() as Document | ShadowRoot;
    const ids = attr(el, name).split(/\s+/).filter(Boolean).slice(0, 8);
    if (typeof root.getElementById !== 'function') return [];
    return ids
      .map((id) => root.getElementById(id))
      .map((at) => (at ? squeeze(attr(at, 'aria-label')) || nameOf(at) : ''))
      .filter(Boolean);
  };

  /** The cell over this one in the first row of its table, when that row is a heading. */
  const columnOf = (cell: Element): Element | null => {
    const row = cell.parentElement as HTMLTableRowElement;
    const top = cell.closest('table')?.rows[0];
    if (!top || !row.cells || top === row || top.cells.length !== row.cells.length) return null;
    const over = top.cells[(cell as HTMLTableCellElement).cellIndex];
    const heads = over.localName === 'th' || top.parentElement?.localName === 'thead';
    return heads && !over.querySelector(FIELDS) ? over : null;
  };
  /** A label for another box than `el`, or an element with one in it. */
  const isLabelOfOther = (node: Element, el: Element) =>
    [node, ...node.querySelectorAll('label')].some((label) => {
      const id = label.localName === 'label' ? attr(label, 'for') : '';
      const root = el.getRootNode() as Document | ShadowRoot;
      const box = id && typeof root.getElementById === 'function' ? root.getElementById(id) : null;
      return !!box && box !== el;
    });
  /** It asks for a secret in any form. */
  const asksAlone = (text: string) =>
    !!rule.asks({ labels: [text] }, () => ({
      kind: null,
      signs: false,
      sent: false,
      pays: false,
      card: false,
      holds: null,
    }));
  /**
   * The words beside a field that has no label of its own, best first: its table row, what is
   * before it, the head of its column, and a caption right after it in the same small box.
   *
   * "*", "(required)", "At least 8 characters" and a line of help are no name. The piece before
   * them, up to three back in the same row or small box, is one more name when it asks for a secret.
   */
  const besideIt = (el: Element, look: Look): string[] => {
    const out: string[] = [];
    const cell = el.closest('td,th');
    let passed = 0;
    const goesOn = (text: string) => {
      passed += 1;
      const isName = text.length <= 160 && !rule.nameless(text);
      if (isName) look.beside.set(el, text);
      return passed < 4 && !isName;
    };
    for (let at = cell?.previousElementSibling; at; at = at.previousElementSibling) {
      if (at.querySelector(FIELDS) || (passed > 0 && isLabelOfOther(at, el))) break;
      const text = textOf(at);
      if (!text) continue;
      if (passed === 0 || asksAlone(text)) {
        out.push(text);
        look.cells.add(at);
      }
      if (!goesOn(text)) break;
    }
    /** The first text on one side, and past what is no name one that asks for a secret. */
    const near = (
      level: number,
      from: Element,
      way: 'previousSibling' | 'nextSibling'
    ): string[] => {
      const found: string[] = [];
      for (let node: Element | null = from; node && level < 4; level += 1) {
        const parent = up(node);
        const alone = !!parent && boxesUnder(parent, look).length < 2;
        // After a box in a row of boxes stands the name of the next one.
        if (way === 'nextSibling' && !alone) return found;
        for (let at = node[way]; at; at = at[way]) {
          const other = at as Element;
          if (at.nodeType === 1) {
            if (other.matches(FIELDS) || other.querySelector(FIELDS)) return found;
            if (way === 'nextSibling' && (other.matches(BUTTONS) || other.querySelector(BUTTONS)))
              return found;
            if (found.length > 0 && isLabelOfOther(other, el)) return found;
          }
          const text = textOf(at);
          if (!text) continue;
          if (found.length === 0)
            found.push(text.length > (way === 'nextSibling' ? 60 : 160) ? '' : text);
          else if (text.length <= 160 && asksAlone(text)) found.push(text);
          if (way === 'nextSibling' || !goesOn(text)) return found;
        }
        const ends = /^(body|form|td|th|fieldset|table|main|html)$/;
        if (!parent || !alone || ends.test(parent.localName)) return found;
        node = parent;
      }
      return found;
    };
    if (out.length === 0) out.push(...near(0, el, 'previousSibling'));
    const column = cell && columnOf(cell);
    if (column) {
      out.push(textOf(column));
      look.cells.add(column);
    }
    // "[ ] Password", but not "[ ] at least 8 characters" where a label stands before the box.
    const [after = ''] = near(2, el, 'nextSibling');
    if (rule.label(after) || !out.some(Boolean)) out.push(after);
    return out;
  };

  type Words = {
    /** Everything a person reads as the field's name, best first. */
    visible: string[];
    description: string;
    names: string[];
  };
  const wordsOf = (el: Element, look: Look): Words => {
    const seen = look.words.get(el);
    if (seen) return seen;
    const visible: string[] = [];
    const add = (text: string) => {
      const clean = text.trim();
      if (clean && !visible.includes(clean)) visible.push(clean);
    };
    for (const label of labelsFor(el, look)) add(nameOf(label));
    const said = byIds(el, 'aria-labelledby');
    add(said.join('\n'));
    said.forEach(add);
    add(squeeze(attr(el, 'aria-label')));
    const host = (el.getRootNode() as ShadowRoot).host as Element | undefined;
    if (visible.length === 0 && host) {
      // A web component often keeps its label on the element that holds the shadow root.
      add(squeeze(attr(host, 'aria-label') || attr(host, 'label')));
      if (visible.length === 0) for (const label of labelsFor(host, look)) add(nameOf(label));
      if (visible.length === 0) besideIt(host, look).forEach(add);
    }
    if (visible.length === 0) besideIt(el, look).forEach(add);
    for (const name of ['placeholder', 'aria-placeholder', 'data-placeholder', 'title'])
      add(squeeze(attr(el, name)));
    const browser = named.get(el);
    if (browser && browser.words === visible.join('\n')) add(browser.name);
    const out = {
      visible,
      description: byIds(el, 'aria-describedby').join('\n'),
      names: [attr(el, 'name'), attr(el, 'id'), host ? attr(host, 'name') : ''].filter(Boolean),
    };
    look.words.set(el, out);
    return out;
  };
  /** What a person reads as its name: "Quality", not the star beside it. */
  const labelOf = (el: Element, look: Look) => {
    const { visible } = wordsOf(el, look);
    const name = visible.find((said) => !rule.nameless(said)) || look.beside.get(el) || visible[0];
    return squeeze(name || '').toLowerCase();
  };

  /** The form a field belongs to, else its dialog, else the nearest box that holds a button. */
  const scopeOf = (el: Element, look = newLook()): Element => {
    const own = (el as HTMLInputElement).form;
    if (own) return own;
    for (let at: Element | null = el; at; at = up(at)) {
      const near = at.closest('form,[role="form"],dialog,[role="dialog"]');
      if (near) return near;
      const root = at.getRootNode() as ShadowRoot;
      if (!root || !root.host) break;
      at = root.host;
    }
    let node = up(el);
    for (let level = 0; node && level < 8; level += 1) {
      const at: Element = node;
      if (once(look.buttons, at, () => !!at.querySelector(BUTTONS))) return at;
      node = up(at);
    }
    return document.body || document.documentElement;
  };

  const isShown = (el: Element, look: Look) =>
    once(look.shown, el, () => {
      const box = el.getBoundingClientRect();
      return (
        el.isConnected &&
        (box.width > 0 || box.height > 0) &&
        view.getComputedStyle(el).visibility !== 'hidden'
      );
    });
  const formOf = (el: Element) => (el as HTMLInputElement).form || null;

  /** A password field this one replaced: same name, id or label, and the first one is gone. */
  const replacesPassword = (el: Element, look: Look): boolean => {
    if (prints.length === 0 || !isTextField(el)) return false;
    const label = labelOf(el, look);
    const form = formOf(el);
    return prints.some((print) => {
      const was = print.of && print.of.deref();
      const home = print.form && print.form.deref();
      if (was === el) return true;
      if (was && isPassword(was) && isShown(was, look)) return false;
      if (home && home.isConnected && home !== form) return false;
      if (label && print.label !== label) {
        // Named or numbered alike, but another question. An unnamed box may show its text now.
        if (print.label || valueOf(el) === '') return false;
      }
      return (
        (print.name !== '' && print.name === attr(el, 'name')) ||
        (print.id !== '' && print.id === el.id) ||
        (print.label !== '' && print.label === label)
      );
    });
  };

  const valueOf = (el: Element) => (el as HTMLInputElement).value || '';
  /** `el` has a label of its own, which is not the one the password box had. */
  const isNamedApart = (el: Element, was: Element, look: Look) => {
    const label = labelOf(el, look);
    if (label === '') return false;
    const print = printOf(was);
    return label !== (print ? print.label : labelOf(was, look));
  };
  /** Both are in one small box that holds no other text box. */
  const inOneBox = (a: Element, b: Element, look: Look) => {
    let box = up(a);
    for (let level = 0; box && level < 4 && !box.contains(b); level += 1) box = up(box);
    return !!box && box.contains(b) && boxesUnder(box, look).length === 2;
  };
  /**
   * The second half of a "show password" pair: a text box that holds the same text as a password
   * box, or that stands in its place while it is hidden. Only whether they match is known.
   */
  const showsPassword = (el: Element, look: Look): boolean => {
    if (passwords.length === 0 || !isTextField(el)) return false;
    const mine = valueOf(el);
    return passwords.some((each) => {
      const was = each.deref();
      if (!was || was === el) return false;
      const same = mine !== '' && mine === valueOf(was);
      if (same && mine.length >= 6) return true;
      const swapped = was.isConnected && !isShown(was, look) && isShown(el, look);
      return (same || swapped) && inOneBox(el, was, look) && !isNamedApart(el, was, look);
    });
  };

  const printOf = (el: Element) => prints.find((each) => each.of && each.of.deref() === el);
  /** Remember a field. `print` keeps its name and label too, so only for a real password box. */
  const markAs = (el: Element, how: 'password' | 'masked', print = how === 'password') => {
    if (marked.get(el) === 'password' || (how === 'masked' && marked.has(el))) return;
    marked.set(el, how);
    if (how !== 'password' || passwords.length >= 400) return;
    passwords.push(new WeakRef(el));
    const label = labelOf(el, newLook());
    askedAs.set(el, label);
    if (!print || prints.length >= 200) return;
    const form = formOf(el);
    prints.push({
      name: attr(el, 'name'),
      id: el.id,
      label,
      form: form ? new WeakRef<Element>(form) : null,
      of: new WeakRef(el),
    });
  };
  /** The next step may ask for another password in the same element. */
  const printAgain = (el: Element, look: Look) => {
    const label = labelOf(el, look);
    askedAs.set(el, label);
    const print = printOf(el);
    if (print) Object.assign(print, { name: attr(el, 'name'), id: el.id, label });
  };
  /**
   * A password box the page now uses for its next question: the same element, emptied, with another
   * label (React keeps the element of the step before, and a form with numbered boxes its name and
   * id too). It holds nothing of the password, so it is judged like any box from here on. One that
   * kept its text or its label is the same box shown as text. The print stays, for a box drawn
   * later under the old label.
   */
  const isReused = (el: Element, look = newLook()): boolean => {
    const was = askedAs.get(el);
    if (was === undefined || isPassword(el) || valueOf(el) !== '') return false;
    const label = labelOf(el, look);
    if (label === '' || label === was) return false;
    const print = printOf(el);
    if (print) print.of = null;
    askedAs.delete(el);
    marked.delete(el);
    const i = passwords.findIndex((each) => each.deref() === el);
    if (i >= 0) passwords.splice(i, 1);
    return true;
  };
  /**
   * A password box that shows its text now, under the label it had. Under another label it may be
   * protected itself, but it says nothing about the form around it, which is that of another step.
   */
  const isPrinted = (el: Element, look: Look) => printOf(el)?.label === labelOf(el, look);
  const markWithin = (node: Node) => {
    if (node.nodeType !== 1 && node.nodeType !== 11 && node.nodeType !== 9) return;
    const root = node as Element;
    if (node.nodeType === 1 && isPassword(root)) markAs(root, 'password');
    for (const el of root.querySelectorAll('input')) if (isPassword(el)) markAs(el, 'password');
  };

  /** The text boxes of an element, itself included, in the order they stand. */
  const boxesIn = (el: Element) => [el, ...el.querySelectorAll(TEXT_FIELDS)].filter(isTextField);
  /**
   * A new text box is the old password box when it came with the same text, or when it was put
   * where that one was, with no label of its own that says otherwise. A box that only came soon
   * after ("Reason for change", once the signature dialog closed) is a new question.
   */
  const takesPlace = (el: Element, alone: boolean, into: Node, was: Gone, look: Look) => {
    if (valueOf(el) !== '' && valueOf(el) === valueOf(was.el)) return true;
    if (!alone || !was.alone || into !== was.from || isNamedApart(el, was.el, look)) return false;
    const [before, now] = [attr(was.el, 'name'), attr(el, 'name')];
    return before === '' || now === '' || before === now || el.parentNode === into;
  };
  const keepsGone = (now: number) => gone.filter((each) => now - each.at < 2000);

  const onChange = (records: MutationRecord[]) => {
    const now = performance.now();
    gone = keepsGone(now);
    // By the time a change is reported the page has made all of it: label, name, text.
    const freed = new Set<Element>();
    for (const record of records) {
      if (record.type === 'attributes') {
        const el = record.target as Element;
        if (isPassword(el)) markAs(el, 'password');
        else if (
          el.localName === 'input' &&
          (record.oldValue || '').trim().toLowerCase() === 'password' &&
          !freed.has(el)
        ) {
          if (isReused(el)) freed.add(el);
          else markAs(el, 'password');
        }
        continue;
      }
      for (const node of record.addedNodes) {
        markWithin(node);
        if (node.nodeType === 1) watchRootsIn(node as Element);
      }
      for (const node of record.removedNodes) {
        if (node.nodeType !== 1) continue;
        const boxes = boxesIn(node as Element);
        for (const el of boxes) {
          if (!isPassword(el) && marked.get(el) !== 'password') continue;
          markAs(el, 'password');
          if (!el.isConnected)
            gone.push({ el, from: record.target, alone: boxes.length === 1, at: now });
        }
      }
    }
    if (gone.length === 0) return;
    // Held for these two seconds only.
    view.setTimeout(() => {
      gone = keepsGone(performance.now());
    }, 2100);
    const look = newLook();
    const held = gone.filter((was) => valueOf(was.el).length >= 6);
    for (const el of held.length > 0 ? document.querySelectorAll(TEXT_FIELDS) : [])
      if (held.some((was) => valueOf(el) === valueOf(was.el))) markAs(el, 'password', false);
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node.nodeType !== 1 || !node.isConnected) continue;
        const boxes = boxesIn(node as Element);
        for (const el of boxes) {
          if (marked.get(el) === 'password') continue;
          if (gone.some((was) => takesPlace(el, boxes.length === 1, record.target, was, look)))
            markAs(el, 'password', false);
        }
      }
    }
  };
  const observer = new view.MutationObserver(onChange);
  const watch = (root: Node) => {
    if (observed.has(root)) return;
    observed.add(root);
    shadows = shadows || root.nodeType === 11;
    observer.observe(root, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ['type'],
      attributeOldValue: true,
    });
    markWithin(root);
  };
  const watchRootsIn = (el: Element) => {
    for (const each of [el, ...el.querySelectorAll('*')]) {
      if (!each.shadowRoot) continue;
      watch(each.shadowRoot);
      for (const child of each.shadowRoot.children) watchRootsIn(child);
    }
  };
  /** Every root script can reach. A closed shadow root is reached by its own nodes only. */
  const roots = (): Array<Document | ShadowRoot> => {
    const out: Array<Document | ShadowRoot> = [document];
    for (let i = 0; i < out.length; i += 1) {
      watch(out[i]);
      for (const el of out[i].querySelectorAll('*')) if (el.shadowRoot) out.push(el.shadowRoot);
    }
    return out;
  };

  const buttonText = (el: Element) =>
    el.localName === 'input'
      ? attr(el, 'value')
      : attr(el, 'aria-label') || squeeze(el.textContent || '').slice(0, 80);
  /** Text boxes of an element and of the open shadow roots in it. */
  const fieldsIn = (scope: Element | ShadowRoot): Element[] => {
    const out: Element[] = [...scope.querySelectorAll(TEXT_FIELDS)];
    if (shadows)
      for (const el of scope.querySelectorAll('*'))
        if (el.shadowRoot) out.push(...fieldsIn(el.shadowRoot));
    return out;
  };
  /**
   * What stands right above an element: the few lines before it, and the headings among them, each
   * at the first level that has any.
   */
  const over = (el: Element): { above: string; headings: string[] } => {
    const lines: string[] = [];
    const headings: string[] = [];
    let node: Element | null = el;
    for (let level = 0; node && level < 3; level += 1) {
      const [hadLines, hadHeadings] = [lines.length > 0, headings.length > 0];
      for (let at = node.previousElementSibling; at; at = at.previousElementSibling) {
        const text = !hadLines && lines.length < 3 ? textOf(at) : '';
        if (text) lines.unshift(text);
        if (hadHeadings || headings.length > 2) continue;
        const said = at.matches(HEADINGS) ? at : [...at.querySelectorAll(HEADINGS)].pop();
        if (said) headings.push(textOf(said, 160));
      }
      node = up(node);
    }
    return { above: lines.join('\n'), headings };
  };
  /** Tokens that say a box holds a contact detail, and types that hold no secret. */
  const CONTACT =
    /^(?:name|honorific|given|family|additional|nickname|tel|street|address|postal|country|organization|bday|sex|language|url|photo|transaction)(?:-|$)/;
  const kindOf = (el: Element, look: Look): Form => {
    const scope = scopeOf(el, look);
    const seen = look.forms.get(scope);
    if (seen) return seen;
    const fields = fieldsIn(scope).slice(0, 200);
    if (isTextField(el) && !fields.includes(el)) fields.push(el);
    const boxes = fields.map((box) => ({
      labels: wordsOf(box, look).visible,
      // One it was once counts too, a copy that shows the same text does not: it is one password.
      password: isPassword(box) || isPrinted(box, look),
      card: tokensOf(box).some((token) => token.startsWith('cc-')),
      ...plainOf(box),
    }));
    const near = over(scope);
    const facts: FormFacts = {
      boxes,
      buttons: [...scope.querySelectorAll(BUTTONS)].slice(0, 60).map(buttonText),
      headings: [
        ...byIds(scope, 'aria-labelledby'),
        attr(scope, 'aria-label'),
        ...[...scope.querySelectorAll(HEADINGS)].slice(0, 20).map((said) => textOf(said, 160)),
        ...near.headings,
      ].filter(Boolean),
      above: near.above,
      text: textOf(scope, 1200, look.cells),
      window: /^(?:body|html)$/.test(scope.localName),
    };
    const out = { ...rule.formOf(facts), passwords: boxes.filter((box) => box.password).length };
    look.forms.set(scope, out);
    return out;
  };
  /** What its type and its tokens say a box is, when that is no secret. */
  const plainOf = (el: Element): { who?: boolean; other?: boolean } => {
    const [type, tokens] = [typeOf(el), tokensOf(el)];
    if (type === 'email' || tokens.some((token) => /^(?:username|email)$/.test(token)))
      return { who: true };
    const other =
      /^(?:search|url)$/.test(type) ||
      DATE_TYPES.has(type) ||
      tokens.some((it) => CONTACT.test(it));
    return other ? { other } : {};
  };

  const EYE =
    /(?:^|[\s_-])(?:fa|bi|mdi|ti|ri|pi|icon|lucide|anticon|ion|ph)-eye(?:$|[\s_-])|(?:^|[\s_-])eye-?(?:slash|off|invisible)(?:$|[\s_-])/i;
  /** A control named for a password by the page's own code: `toggle-password`, `wp-hide-pw`. */
  const TOGGLE = new RegExp(
    '(?:toggle|show|hide|reveal|unmask)[_-]*(?:password|passwd|(?:pass|pswd|pwd|pw)(?![a-z]))' +
      '|password[_-]*(?:toggle|visibility)|(?:^|[^a-z])(?:pass|pswd|pwd|pw)[_-]+(?:toggle|show|hide|reveal|visib)'
  );
  const isToggle = (el: Element) =>
    TOGGLE.test(
      `${attr(el, 'class')} ${el.id}`.replace(/([a-z\d])([A-Z])/g, '$1-$2').toLowerCase()
    );
  /** A person can press it. A click handler cannot be seen, but the pointer over it can. */
  const isPressed = (el: Element) =>
    el.matches(
      'button,a,summary,[role="button"],[role="switch"],[role="link"],[onclick],[tabindex]'
    ) ||
    (el.localName === 'label' && !!el.querySelector('input[type=checkbox]')) ||
    view.getComputedStyle(el).cursor === 'pointer';
  /**
   * A show or hide control in the small box that holds this field and no other. Beside a field
   * with a label of its own it must be about the field: it names the password, or it is an eye to
   * press. A "Show" link can fold a section, and an eye clinic decorates its forms with eyes.
   */
  const besideReveal = (el: Element, labelled: boolean, look: Look): boolean => {
    let box = up(el);
    for (let level = 0; box && level < 3; level += 1) {
      if (/^(body|form|html|table|tr)$/.test(box.localName)) return false;
      if (boxesUnder(box, look).length > 1) return false;
      const near = box.querySelectorAll(
        'button,[role="button"],[role="switch"],a,label,i,svg,span,input[type=checkbox]'
      );
      for (const other of [...near].slice(0, 40)) {
        if (other === el || other.contains(el)) continue;
        if (isToggle(other)) return true;
        const words = [
          attr(other, 'aria-label') || attr(other, 'title') || textOf(other, 60),
          other.localName === 'button' ? squeeze(other.textContent || '').slice(0, 60) : '',
        ].filter(Boolean);
        const said = words.map(rule.reveal);
        const eye = [other, ...other.querySelectorAll('i,svg,span')].some((icon) =>
          EYE.test(attr(icon, 'class'))
        );
        const token = tokensOf(el).includes('new-password');
        if (!labelled && (said.some(Boolean) || eye) && (token || isPressed(other))) return true;
        if (!labelled || !isPressed(other)) continue;
        if (said.includes('password')) return true;
        if (said.some(Boolean) && el.id !== '' && attr(other, 'aria-controls') === el.id)
          return true;
        // "View scan" has an eye too.
        if (eye && (words.length === 0 || said.some(Boolean))) return true;
      }
      box = up(box);
    }
    return false;
  };

  /** The nearest words over a row of boxes that say more than "Digit 1". */
  const headingOver = (group: Element): string => {
    let node: Element | null = group;
    for (let level = 0; node && level < 5; level += 1) {
      const own = node.querySelector(HEADINGS);
      const around = [
        byIds(node, 'aria-labelledby').join(' ') ||
          squeeze(attr(node, 'aria-label')) ||
          textOf(own) ||
          textOf(node, 200),
      ];
      for (let at = node.previousElementSibling; at; at = at.previousElementSibling)
        around.push(textOf(at, 200));
      const text = around.find((said) => !rule.quiet(said));
      if (text) return text;
      node = up(node);
    }
    return '';
  };
  const isCode = (verdict: ReturnType<WordRule['label']>) =>
    /^(?:code|password|bare-code)$/.test(verdict?.kind || '');
  /** Boxes of one character each: a code typed digit by digit, unless they are named otherwise. */
  const isSplitCode = (el: Element, look: Look): boolean => {
    const one = (box: Element) =>
      box.localName === 'input' &&
      isTextField(box) &&
      (attr(box, 'maxlength') === '1' ||
        wordsOf(box, look).visible.some(
          (said) => rule.quiet(said) && /(?:digit|character|code|box)\W*\d/i.test(said)
        ));
    if (!one(el)) return false;
    let group = up(el);
    let boxes: Element[] = [];
    for (let level = 0; group && boxes.length < 4; level += 1) {
      const all = boxesUnder(group, look);
      if (level > 3 || all.length > 24 || all.some((box) => !one(box))) return false;
      boxes = all;
      if (boxes.length < 4) group = up(group);
    }
    if (!group) return false;
    if (boxes.some((box) => tokensOf(box).includes('one-time-code'))) return true;
    const said = headingOver(group);
    const says = [...boxes.map((box) => wordsOf(box, look).visible[0] || ''), said];
    if (says.some((text) => rule.codeWasSent(text) || isCode(rule.label(text)))) return true;
    // "Participant code", "Date of birth": boxes with a subject of their own.
    if (rule.otherSubject(said)) return false;
    // Nothing names the boxes: treat them as the code they look like.
    return (
      said === '' ||
      /\bverif|\bauthenticat/i.test(said) ||
      boxes.some((box) => wordsOf(box, look).names.map(rule.name).some(isCode)) ||
      kindOf(el, look).sent
    );
  };

  /**
   * For a box with no words of its own: the names of the groups it stands in, and the label of the
   * first box in its row when that is a card number or a code ("Card number" over four boxes).
   */
  const groupOf = (el: Element, look: Look): string[] => {
    const out: string[] = [];
    for (let group = up(el), level = 0; group && level < 5; group = up(group), level += 1) {
      if (/^(form|body|html)$/.test(group.localName)) break;
      const legend = group.localName === 'fieldset' ? group.querySelector('legend') : null;
      out.push(...byIds(group, 'aria-labelledby'), attr(group, 'aria-label'), textOf(legend));
    }
    for (let row = up(el), level = 0; row && level < 3; row = up(row), level += 1) {
      const boxes = boxesUnder(row, look);
      if (boxes.length > 8) break;
      const named = boxes
        .slice(0, Math.max(0, boxes.indexOf(el)))
        .reverse()
        .find((box) => wordsOf(box, look).visible.length > 0);
      if (named) {
        const said = wordsOf(named, look).visible;
        out.push(...said.filter((text) => /^(?:card|code)$/.test(rule.label(text)?.kind || '')));
        break;
      }
      if (/^(form|body|html|fieldset|table)$/.test(row.localName)) break;
    }
    return out.filter(Boolean);
  };

  const isMasked = (el: Element): boolean => {
    const style = view.getComputedStyle(el) as CSSStyleDeclaration & {
      webkitTextSecurity?: string;
    };
    const security =
      style.webkitTextSecurity || style.getPropertyValue('-webkit-text-security') || 'none';
    return (
      (security !== 'none' && security !== '') || /text-security/i.test(style.fontFamily || '')
    );
  };

  type Found = { kind: ProtectedKind; reason: ProtectedReason };
  const REASONS: Record<Asked['by'], ProtectedReason> = {
    says: 'says',
    'beside-card': 'beside-card',
    account: 'sign-in',
    verify: 'verify-step',
    payment: 'payment-form',
  };
  const judge = (el: Element, look: Look): Found | null => {
    const tag = el.localName;
    const type = typeOf(el);
    if (type === 'hidden' || NOT_TYPED.has(type)) return null;
    // 1. Signs that decide by themselves.
    if (isPassword(el)) {
      markAs(el, 'password');
      printAgain(el, look);
      return { kind: 'password', reason: 'password-input' };
    }
    if (marked.get(el) === 'password' && !isReused(el, look))
      return { kind: 'password', reason: 'was-password' };
    const tokens = tokensOf(el);
    const picked = tag === 'select' || type === 'month';
    if (tokens.includes('one-time-code')) return { kind: 'code', reason: 'autocomplete-code' };
    if (tokens.some((token) => /^cc-[a-z]/.test(token)))
      return { kind: 'card', reason: 'autocomplete-card' };
    const words = wordsOf(el, look);
    // A user name box carries the token of the password beside it on some pages.
    if (
      tokens.includes('current-password') &&
      tag !== 'select' &&
      !(words.visible.some(rule.identity) && kindOf(el, look).passwords > 0)
    )
      return { kind: 'password', reason: 'autocomplete-password' };
    if (tag !== 'select' && (marked.has(el) || isMasked(el))) {
      markAs(el, 'masked');
      return { kind: 'masked', reason: 'masked-text' };
    }
    if (replacesPassword(el, look) || showsPassword(el, look)) {
      markAs(el, 'password', false);
      return { kind: 'password', reason: 'was-password' };
    }
    // Words never decide about dates, colours, sliders, email and web addresses.
    if (!picked && (DATE_TYPES.has(type) || type === 'email' || type === 'url')) return null;
    // An editable box is called by its words like any other; an element with only a token is not.
    const control = tag === 'input' || tag === 'textarea' || tag === 'select';
    if (!control && !el.matches(EDITABLE)) return null;
    // 2 and 3. Its words, and the kind of form it stands in.
    const asked = rule.asks(
      {
        labels: words.visible,
        description: words.description,
        names: words.names,
        postal: tokens.includes('postal-code'),
        fresh: tokens.includes('new-password'),
        lines: tag === 'textarea' || attr(el, 'aria-multiline') === 'true',
        picked,
        group: () => groupOf(el, look),
        ...plainOf(el),
      },
      () => kindOf(el, look)
    );
    if (asked) return { kind: asked.kind, reason: REASONS[asked.by] };
    if (picked || tag !== 'input' || words.visible.some(rule.identity)) return null;
    if (isSplitCode(el, look)) return { kind: 'code', reason: 'split-code' };
    return besideReveal(el, words.visible.length > 0, look)
      ? { kind: 'password', reason: 'show-control' }
      : null;
  };

  const elementOf = (target: unknown): Element | null => {
    const node = target as Node | null;
    if (!node || typeof node.nodeType !== 'number') return null;
    return node.nodeType === 1 ? (node as Element) : up(node);
  };
  const emptyOf = (el: Element) =>
    el.localName === 'input' || el.localName === 'textarea' || el.localName === 'select'
      ? (el as HTMLInputElement).value === ''
      : (el.textContent || '').trim() === '';
  const answer = (el: Element, found: Found): ProtectedField => ({ ...found, empty: emptyOf(el) });

  /** Where words count as beside a field: its form or dialog, else the few boxes around it. */
  const besideOf = (el: Element): { small: Element; all: Element } => {
    let small = el;
    for (let level = 0; level < 3; level += 1) {
      const next = up(small);
      if (!next || /^(form|body|html|table|tbody|main)$/.test(next.localName)) break;
      small = next;
    }
    const scope = scopeOf(el);
    return { small, all: /^(body|html)$/.test(scope.localName) ? small : scope };
  };
  /** What one protected field holds, how to find it in a text, and where the page may draw it. */
  type Held = {
    value: string;
    /** No ordinary text has it: it is left out everywhere, not only beside its field. */
    telling: boolean;
    find: RegExp;
    /** The few boxes around it, and its form or dialog. */
    small: Element;
    all: Element;
    el: Element;
  };
  const bareOf = (text: string) => text.replace(/[^\p{L}\p{N}]/gu, '');
  const literal = (text: string) =>
    text.replace(/[\\^$.*+?()[\]{}|/]/g, '\\$&').replace(/ /g, '\\s+');
  const heldIn = (el: Element, value: string): Held => {
    const telling = value.length >= 6 && /[^\p{L}\s]/u.test(value);
    const bare = [...bareOf(value)];
    // "4111 1111 1111 1111" on the picture of the card is the number in the box.
    const spread = bare.length >= 4 && bare.length <= 40 && bare.some((it) => /\p{N}/u.test(it));
    const said = [literal(value), ...(spread ? [bare.join('[^\\p{L}\\p{N}]{0,3}')] : [])].join('|');
    const find = telling ? said : `(?<![\\p{L}\\p{N}])(?:${said})(?![\\p{L}\\p{N}])`;
    return { value, telling, find: new RegExp(find, 'gu'), el, ...besideOf(el) };
  };
  const holds = (held: Held, text: string) => text.search(held.find) >= 0;
  /** What the protected fields hold now. */
  const holding = (fields: Element[]): Held[] => {
    for (const each of asked) {
      const el = each.deref();
      if (el && el.isConnected && !fields.includes(el)) fields.push(el);
    }
    const out: Held[] = [];
    let row: Array<{ el: Element; value: string }> = [];
    /** Boxes of one character each hold one code. */
    const endRow = () => {
      if (row.length > 3) out.push(heldIn(row[0].el, row.map((each) => each.value).join('')));
      row = [];
    };
    for (const el of fields) {
      const own = el.matches('input,textarea,select') ? valueOf(el) : el.textContent || '';
      const value = squeeze(own);
      if (value.length !== 1) endRow();
      else row.push({ el, value });
      if (value) out.push(heldIn(el, value));
    }
    endRow();
    return out.sort((a, b) => b.value.length - a.value.length);
  };
  /** Every element and text under `top` in the order of the page, open shadow roots included. */
  const walk = (top: Node, visit: (node: Node) => void) => {
    let left = 20_000;
    const under = (from: Node) => {
      const walker = document.createTreeWalker(from, 5);
      for (let node: Node | null = from; node && left > 0; node = walker.nextNode()) {
        left -= 1;
        visit(node);
        const inside = node.nodeType === 1 && (node as Element).shadowRoot;
        if (inside) under(inside);
      }
    };
    under(top);
  };
  /**
   * What the page draws in pieces, one after the other: a card number in groups of four, a code
   * with one character in each box. The boxes of a code are often no part of the form its input
   * is in, so every short text of the document is strung together, and the value looked up there.
   */
  const inPieces = (held: Held[], fields: Set<Element>) => {
    const pieces: Array<Text | null> = [];
    const skipped = new Set<Node>();
    walk(document.body || document.documentElement, (node) => {
      const by = node.parentElement;
      if (by && skipped.has(by)) skipped.add(node);
      if (node.nodeType === 1) {
        const el = node as Element;
        if (fields.has(el) || /^(?:script|style|select|datalist)$/.test(el.localName))
          skipped.add(el);
        return;
      }
      // A shadow root is walked too, and has no text of its own.
      if (node.nodeType !== 3 || skipped.has(node)) return;
      const text = (node as Text).data;
      if (text.trim() === '') return;
      // A sentence is no piece of a value, and no two pieces stand around one.
      pieces.push(text.trim().length <= 40 ? (node as Text) : null);
    });
    /** The pieces as one text without what `drop` finds, and where each character of it is from. */
    const strung = (drop: RegExp) => {
      const from: Array<{ piece: number; at: number }> = [];
      const said: string[] = [];
      pieces.forEach((node, piece) =>
        [...(node ? node.data : '\n')].reduce((at, char) => {
          if (!node || !drop.test(char)) {
            said.push(char);
            for (let unit = 0; unit < char.length; unit += 1) from.push({ piece, at: at + unit });
          }
          return at + char.length;
        }, 0)
      );
      return { said: said.join(''), from };
    };
    const forms = [/\s/u, /[^\p{L}\p{N}]/u].map((drop) => ({ drop, ...strung(drop) }));
    const single = (node: Text | null | undefined) => !!node && [...node.data.trim()].length === 1;
    const out: Array<{ nodes: Text[]; says: string[] }> = [];
    for (const { value, telling, small, all } of held)
      for (const { drop, said, from } of forms) {
        const key = [...value].filter((char) => !drop.test(char)).join('');
        if (key.length < 2) continue;
        for (let i = said.indexOf(key); i >= 0; i = said.indexOf(key, i + 1)) {
          const [first, last] = [from[i], from[i + key.length - 1]];
          const nodes = pieces.slice(first.piece, last.piece + 1) as Text[];
          if (nodes.length < 2) continue;
          const [before, after] = [
            nodes[0].data.slice(0, first.at),
            nodes[nodes.length - 1].data.slice(last.at + 1),
          ];
          if (/[\p{L}\p{N}]$/u.test(before) || /^[\p{L}\p{N}]/u.test(after)) continue;
          const near = nodes.every((node) => (value.length > 3 ? all : small).contains(node));
          // "4", "8", "2", "1" far from the field is its code only when the row has no more.
          const row =
            nodes.every(single) &&
            (near ||
              (value.length > 3 &&
                !single(pieces[first.piece - 1]) &&
                !single(pieces[last.piece + 1])));
          if (!row && !(key.length >= 6 && (telling || near))) continue;
          const says = nodes.map((_, at) => (at === 0 ? `${before}(hidden)` : ''));
          says[says.length - 1] = after;
          out.push({ nodes, says });
        }
      }
    return out;
  };
  /**
   * The words around a text ask for a secret: its own line, or the line before it when no value
   * stands there. "CVC <b>737</b>" on the picture of a card, "PIN" over "4821" in a summary. The
   * last label of a form is no line before the paragraph that follows the form.
   */
  const isAskedFor = (node: Node, held: Held[]): boolean => {
    for (let by = up(node), level = 0; by && level < 4; by = up(by), level += 1) {
      const lines = textOf(by, 4000, undefined, node).split('\n');
      const i = lines.findIndex((line) => line.includes(HERE));
      if (i < 0) return false;
      const own = lines[i].replace(HERE, ' ');
      if (own.length <= 300 && rule.form(own)) return true;
      if (by.querySelector('input:not([type="hidden"]),textarea,select')) return false;
      const before = lines[i - 1];
      if (before)
        return before.length <= 300 && rule.form(before) && !held.some((it) => holds(it, before));
      if (/^(?:body|main|html)$/.test(by.localName)) return false;
    }
    return false;
  };
  /** Where the page itself draws them, and the words beside a field that have its value in them. */
  const drawing = (held: Held[], fields: Set<Element>) => {
    const drawn = new Map<Node, string | null>();
    const beside = new Set<string>();
    for (const each of held) {
      const { el, value, small, all } = each;
      // Three characters or less are in many words: only a text that is nothing else counts.
      const isNear = (text: string, by: Element) =>
        value.length >= 4
          ? holds(each, text)
          : text === value && (value.length === 3 || small.contains(by));
      const note = (text: string, by: Element) => {
        const said = squeeze(text.slice(0, 400));
        if (said.length <= 300 && isNear(said, by)) beside.add(said);
      };
      const visit = (node: Node) => {
        const near = all.contains(node) || node.getRootNode() !== document;
        if (node.nodeType === 1) {
          const by = node as Element;
          if (near) for (const name of ['aria-label', 'title', 'alt']) note(attr(by, name), by);
          // A second box that shows the same text.
          const same = by.matches(TEXT_FIELDS) && !fields.has(by) ? squeeze(valueOf(by)) : '';
          if (same && isNear(same, by)) drawn.set(by, same === value ? '(hidden)' : null);
          return;
        }
        if (node.nodeType !== 3) return;
        const text = squeeze((node as Text).data);
        let by = node.parentElement;
        if (!text || el.contains(node) || (by && /^(?:script|style)$/.test(by.localName))) return;
        if (isNear(text, by || all)) drawn.set(node, null);
        if (!near) return;
        // "Your PIN is <b>4821</b>" is one text to a reader of names.
        note(text, by || all);
        for (let level = 0; by && by !== all && level < 2; level += 1, by = by.parentElement)
          if (by.childNodes.length > 1 && by.childNodes.length < 12) note(by.textContent || '', by);
      };
      walk((each.telling && document.body) || all, visit);
    }
    // A short value, or a plain word, is in many texts: it is this one where the words say so.
    const short = held.filter((each) => !each.telling && each.value.length > 1);
    if (short.length > 0) {
      const any = new RegExp(short.map((each) => each.find.source).join('|'), 'u');
      let left = 400;
      walk(document.body || document.documentElement, (node) => {
        if (node.nodeType !== 3 || drawn.has(node) || !any.test((node as Text).data)) return;
        const by = node.parentElement;
        if (by && (/^(?:script|style)$/.test(by.localName) || by.closest('textarea,option')))
          return;
        if (short.some((each) => each.el.contains(node))) return;
        left -= 1;
        if (left >= 0 && isAskedFor(node, held)) drawn.set(node, null);
      });
    }
    for (const { nodes, says } of inPieces(held, fields)) {
      nodes.forEach((node, i) => {
        if (typeof drawn.get(node) !== 'string') drawn.set(node, says[i]);
      });
      beside.add(squeeze(nodes.map((node) => node.data).join(' ')));
    }
    return { drawn, beside };
  };
  /**
   * Leaves what the protected fields hold now out of a text. A value that no ordinary text has is
   * left out everywhere. A short one, or a plain word, only where the text asks for it or stands
   * beside the field: elsewhere it says nothing, and leaving it out would say that it is the one.
   */
  const hiding = (): ((text: string, near?: boolean, at?: Node | null) => string) => {
    const fields = api.scan().elements;
    const held = holding(fields);
    if (held.length === 0) return (text) => text;
    const { drawn, beside } = drawing(held, new Set(fields));
    const cut = (text: string, close: boolean, at: Node | null) =>
      held.reduce((said, each) => {
        const inForm = !!at && each.value.length >= 4 && each.all.contains(at);
        return each.telling || close || inForm ? said.replace(each.find, '(hidden)') : said;
      }, text);
    return (given, near = false, at = null) => {
      const own = at && at.nodeType === 3 && squeeze(given) === squeeze((at as Text).data);
      const instead = own ? drawn.get(at) : null;
      // How many dots a browser draws says how long the value is.
      const text = (instead ?? given).replace(
        /[\u2022\u25cf\u2b24\u2219\u25e6\u26ab]{2,}/g,
        '(hidden)'
      );
      if (!held.some((each) => holds(each, text))) return text;
      if (near || beside.has(squeeze(text)) || (own && drawn.has(at))) return cut(text, true, at);
      // "PIN" on one line and the value on the next; a list with a PIN and a number of beds.
      let asks = false;
      const lines = text.split('\n').map((line) => {
        const own = line.length <= 300 && rule.form(line);
        const said = cut(line, own || asks, at);
        asks = own && !said.includes('(hidden)');
        return said;
      });
      return cut(lines.join('\n'), false, at);
    };
  };

  const api: ProtectedFieldWorld = {
    check(target, name = '') {
      onChange(observer.takeRecords());
      let el = elementOf(target);
      // A closed shadow root is watched from the first time one of its nodes is asked about.
      const inside = el && el.getRootNode();
      if (inside && inside.nodeType === 11) watch(inside);
      if (!el) return null;
      // Text inside an editable box is judged as the box. A button inside a component is not.
      if (!el.matches(FIELDS)) {
        const button = el.closest('button,a,[role="button"],[role="link"]');
        const holder: Element | null = el.closest(FIELDS);
        if (holder && button && holder.contains(button) && !holder.matches(EDITABLE)) return null;
        el = holder;
      }
      if (!el) return null;
      roots();
      // The name of a heading in an editable box is part of what the box holds, not its label.
      if (name.trim() && el === elementOf(target)) {
        named.delete(el);
        named.set(el, { name, words: wordsOf(el, newLook()).visible.join('\n') });
      }
      const found = judge(el, newLook());
      if (!found) return null;
      const field = el;
      if (inside && inside.nodeType === 11 && !asked.some((each) => each.deref() === field))
        asked.push(new WeakRef(field));
      return answer(el, found);
    },
    scan() {
      onChange(observer.takeRecords());
      return rule.scanning(() => {
        const look = newLook();
        const elements: Element[] = [];
        const fields: ProtectedField[] = [];
        for (const root of roots()) {
          for (const el of root.querySelectorAll(FIELDS)) {
            const found = judge(el, look);
            if (!found) continue;
            elements.push(el);
            fields.push(answer(el, found));
          }
        }
        return { elements, fields };
      });
    },
    drawn() {
      const fields = api.scan().elements;
      const { drawn } = drawing(holding(fields), new Set(fields));
      return { nodes: [...drawn.keys()], says: [...drawn.values()] };
    },
    mark(target) {
      const el = elementOf(target);
      if (!el) return false;
      markAs(el, 'password');
      const root = el.getRootNode();
      if (root && root.nodeType === 11) watch(root);
      return true;
    },
    remembered() {
      onChange(observer.takeRecords());
      const elements: Element[] = [];
      for (const each of passwords) {
        const el = each.deref();
        if (el) elements.push(el);
      }
      return elements;
    },
    hide(texts, near = [], max = []) {
      const hide = hiding();
      return texts.map((given, i) => {
        const most = max[i] ?? Infinity;
        const cut = (text: string) => (text.length > most ? `${text.slice(0, most - 1)}…` : text);
        const text = hide(given, near[i]);
        const short = cut(text);
        // A long line is not read for what it asks, so what is left of it is read again.
        return short === text ? text : cut(hide(short, near[i]));
      });
    },
    hider() {
      const hide = hiding();
      return (text, at) => hide(text, false, at);
    },
  };
  store[KEY] = { document, api };
  roots();
  // A shadow root attached to an element already in the page is a change nothing reports. The
  // press that turns its password into text goes through it first.
  for (const type of ['pointerdown', 'keydown', 'focusin', 'click'])
    document.addEventListener(
      type,
      (event) => {
        for (const node of event.composedPath())
          if ((node as Node).nodeType === 11) watch(node as Node);
      },
      { capture: true, passive: true }
    );
  return api;
}

/**
 * Embedded in the page like the two above. Opens the rule in this document and in every frame of
 * the same site, now and as each one loads: the panel can start a script in the main frame only,
 * and a password can be shown inside a frame long before an agent looks. A frame of another site
 * cannot be reached from here; the driver watches those from the moment it is attached.
 */
export function watchProtectedFields(
  open: (view: Window & typeof globalThis) => unknown,
  view: Window & typeof globalThis = globalThis as unknown as Window & typeof globalThis
): boolean {
  const enter = (frame: Element) => {
    try {
      const inner = (frame as HTMLIFrameElement).contentWindow as
        | (Window & typeof globalThis)
        | null;
      if (inner && inner.document) watchProtectedFields(open, inner);
    } catch {
      // Another site's frame.
    }
  };
  open(view);
  for (const frame of view.document.querySelectorAll('iframe,frame')) enter(frame);
  view.document.addEventListener(
    'load',
    (event) => {
      const el = event.target as Element | null;
      if (el && el.nodeType === 1 && /^i?frame$/.test(el.localName)) enter(el);
    },
    true
  );
  return true;
}

/**
 * The isolated world of the agent's driver. The rule keeps what it remembers in it, so every step
 * that asks the rule, the picture guard included, runs there.
 */
export const AGENT_WORLD = 'biorouter-agent';

/** An expression that installs the rule where it runs and answers its `ProtectedFieldWorld`. */
export const PROTECTED_FIELD_WORLD = `(${protectedFieldWorld.toString()})((${protectedWordRule.toString()})(${JSON.stringify(PROTECTED_WORDS)}))`;

/** Starts the watch in a new document. The value is true, so nothing of the page is answered. */
export const WATCH_PROTECTED_FIELDS = `(() => { ${PROTECTED_FIELD_WORLD}; return true; })()`;

/** The same for a document and its frames of the same site, from one script in the main frame. */
export const WATCH_PROTECTED_FRAMES = `(() => {
  const rule = (${protectedWordRule.toString()})(${JSON.stringify(PROTECTED_WORDS)});
  const world = ${protectedFieldWorld.toString()};
  const watchProtectedFields = ${watchProtectedFields.toString()};
  return watchProtectedFields((view) => world(rule, view));
})()`;

/**
 * `this` is the field a text is about to be inserted into. With true it watches the insert: a
 * protected field that gets the focus before the text arrived loses it again at once, and the caret
 * with it, because Chromium inserts at the caret. A page that moves only the caret is stopped at
 * `textInput`, the last event before the text is there. With false it stops, and answers 'arrived', that other field, or null.
 */
export const WATCH_INSERT_FUNCTION = `function (start) {
  const KEY = Symbol.for('biorouter.insert');
  const known = globalThis[KEY];
  if (known) known.stop();
  delete globalThis[KEY];
  if (!start) return known ? (known.arrived ? 'arrived' : known.other) : null;
  const rule = ${PROTECTED_FIELD_WORLD};
  const own = this;
  const roots = new Set([document, own.getRootNode()]);
  const state = { arrived: false, other: null };
  const isOwn = (to) => to === own || (to.nodeType === 1 && (own.contains(to) || to.contains(own)));
  const watch = (event) => {
    const to = event.composedPath()[0];
    if (!event.isTrusted || !to || state.arrived) return;
    if (event.type === 'input' && isOwn(to)) state.arrived = true;
    else if (!isOwn(to) && rule.check(to)) {
      state.other = to;
      if (event.type === 'focus') { to.blur(); to.ownerDocument.getSelection()?.removeAllRanges(); }
      else { event.preventDefault(); event.stopImmediatePropagation(); }
    }
  };
  const types = ['focus', 'beforeinput', 'textInput', 'input'];
  for (const root of roots) for (const type of types) root.addEventListener(type, watch, true);
  state.stop = () => { for (const root of roots) for (const type of types) root.removeEventListener(type, watch, true); };
  globalThis[KEY] = state;
  return true;
}`;

/** `this` is an element; the argument is the browser's name for it, or none. */
export const CHECK_PROTECTED_FUNCTION = `function (name) { return ${PROTECTED_FIELD_WORLD}.check(this, name); }`;

/** `this` is an element that is or was a password input, found where script cannot look. */
export const MARK_PROTECTED_FUNCTION = `function () { return ${PROTECTED_FIELD_WORLD}.mark(this); }`;

/**
 * The arguments are texts of the page and, for each, whether it stands around a field and how long
 * it may be.
 */
export const HIDE_PROTECTED_FUNCTION = `function (texts, near, max) { return ${PROTECTED_FIELD_WORLD}.hide(texts, near, max); }`;
