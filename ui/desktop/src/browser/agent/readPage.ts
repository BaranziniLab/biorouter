/**
 * `browser_read`: the page, or one element, as Markdown (BB-09, BB-14).
 *
 * The function runs inside the page through `Runtime.callFunctionOn` in an isolated world, so a
 * page cannot replace `getComputedStyle` or the DOM walkers it uses. It reads text only: the
 * values of form fields are never read, a protected field that is no form control (an editable
 * box labelled "Password") included, nor what such a field holds when the page repeats it in its
 * own text. That is asked block by block, because a short PIN or a password that is a plain word is
 * only known by the words around it or by its place in the field's form. Scripts, styles, frames
 * and hidden elements are skipped. `this` is the element to read; with no element it reads the
 * document's body.
 *
 * Exported as source text, and as a callable so the Vitest suite can run it against jsdom.
 */

import { PROTECTED_FIELD_WORLD } from './protectedField';

export function readAsMarkdown(
  this: unknown,
  maxChars: number,
  /** Whether the protected-field rule names this element; its text is left out. */
  isProtected: (el: Element) => boolean = () => false,
  /** Leaves what the protected fields hold out of a text that comes from this node. */
  hide: (text: string, from: Node | null) => string = (text) => text
): { text: string; truncated: boolean } {
  const SKIP = new Set([
    'SCRIPT',
    'STYLE',
    'NOSCRIPT',
    'TEMPLATE',
    'SVG',
    'CANVAS',
    'IFRAME',
    'FRAME',
    'OBJECT',
    'EMBED',
    'HEAD',
    'META',
    'LINK',
    'INPUT',
    'TEXTAREA',
    'SELECT',
    'OPTION',
    'BUTTON',
  ]);
  const BLOCK = new Set([
    'P',
    'DIV',
    'SECTION',
    'ARTICLE',
    'MAIN',
    'HEADER',
    'FOOTER',
    'NAV',
    'ASIDE',
    'FORM',
    'FIELDSET',
    'FIGURE',
    'FIGCAPTION',
    'DETAILS',
    'SUMMARY',
    'ADDRESS',
    'DL',
    'DT',
    'DD',
    'CAPTION',
    'LABEL',
    'LEGEND',
  ]);
  const limit = Number.isFinite(maxChars) && maxChars > 0 ? Math.floor(maxChars) : 20000;
  const self = this as Node | undefined;
  const root: Element | null =
    self && (self as Node).nodeType === 1
      ? (self as Element)
      : (globalThis as unknown as { document: Document }).document.body ||
        (globalThis as unknown as { document: Document }).document.documentElement;
  const view = (globalThis as unknown as { getComputedStyle?: typeof getComputedStyle })
    .getComputedStyle;
  const blocks: string[] = [];
  let size = 0;
  let truncated = false;

  const hidden = (el: Element): boolean => {
    if ((el as HTMLElement).hidden) return true;
    if (el.getAttribute('aria-hidden') === 'true') return true;
    if (isProtected(el)) return true;
    if (!view) return false;
    try {
      const style = view(el);
      return style.display === 'none' || style.visibility === 'hidden';
    } catch {
      return false;
    }
  };
  const squash = (text: string) => text.replace(/\s+/g, ' ');
  const push = (block: string, from: Node) => {
    if (truncated) return;
    // Before the cut, which could leave the first half of a value that is known only whole.
    const trimmed = hide(block, from)
      .replace(/[ \t]+\n/g, '\n')
      .trim();
    if (!trimmed) return;
    if (size + trimmed.length + 2 > limit) {
      const room = limit - size - 2;
      if (room > 20) blocks.push(trimmed.slice(0, room));
      truncated = true;
      return;
    }
    blocks.push(trimmed);
    size += trimmed.length + 2;
  };

  const inline = (node: Node): string => {
    if (node.nodeType === 3) return hide(squash(node.nodeValue || ''), node);
    if (node.nodeType !== 1) return '';
    const el = node as Element;
    if (SKIP.has(el.tagName) || hidden(el)) {
      // A button's label is still prose a reader needs ("Show more").
      if (el.tagName === 'BUTTON' && !hidden(el)) return hide(squash(el.textContent || ''), el);
      return '';
    }
    const inner = () => Array.from(el.childNodes).map(inline).join('');
    switch (el.tagName) {
      case 'BR':
        return '\n';
      case 'A': {
        const text = inner().trim();
        const href = (el as HTMLAnchorElement).href;
        if (!text) return '';
        return href && /^https?:/i.test(href) ? `[${text}](${href})` : text;
      }
      case 'STRONG':
      case 'B': {
        const text = inner().trim();
        return text ? `**${text}**` : '';
      }
      case 'EM':
      case 'I': {
        const text = inner().trim();
        return text ? `*${text}*` : '';
      }
      case 'CODE':
        return `\`${hide((el.textContent || '').trim(), el)}\``;
      case 'IMG': {
        const alt = (el.getAttribute('alt') || '').trim();
        return alt ? `![${hide(alt, el)}]` : '';
      }
      default:
        return inner();
    }
  };

  const tableToMarkdown = (table: Element): string => {
    const rows = Array.from(table.querySelectorAll('tr')).slice(0, 200);
    const cells = rows.map((row) =>
      Array.from(row.children)
        .filter((cell) => cell.tagName === 'TD' || cell.tagName === 'TH')
        .map((cell) => inline(cell).trim().replace(/\|/g, '\\|').replace(/\n/g, ' '))
    );
    const width = Math.max(0, ...cells.map((row) => row.length));
    if (width === 0) return '';
    const padded = cells.map((row) => [...row, ...Array(width - row.length).fill('')]);
    // Row by row: "PIN | 4821" asks for what it says.
    const lineOf = (row: string[], i: number) => hide(`| ${row.join(' | ')} |`, rows[i]);
    const lines = [lineOf(padded[0], 0), `|${' --- |'.repeat(width)}`];
    padded.slice(1).forEach((row, i) => lines.push(lineOf(row, i + 1)));
    const more = table.querySelectorAll('tr').length - rows.length;
    if (more > 0) lines.push(`(${more} more rows)`);
    return lines.join('\n');
  };

  const listLines = (list: Element, depth: number): string[] => {
    const lines: string[] = [];
    let index = 0;
    for (const child of Array.from(list.children)) {
      if (child.tagName !== 'LI' || hidden(child)) continue;
      index += 1;
      const marker = list.tagName === 'OL' ? `${index}.` : '-';
      const own = Array.from(child.childNodes)
        .filter((node) => !(node.nodeType === 1 && /^(UL|OL)$/.test((node as Element).tagName)))
        .map(inline)
        .join('')
        .trim();
      lines.push(`${'  '.repeat(depth)}${marker} ${hide(own, child)}`);
      for (const nested of Array.from(child.children)) {
        if ((nested.tagName === 'UL' || nested.tagName === 'OL') && !hidden(nested)) {
          lines.push(...listLines(nested, depth + 1));
        }
      }
    }
    return lines;
  };

  const walk = (el: Element, listDepth: number) => {
    if (truncated) return;
    if (SKIP.has(el.tagName) || hidden(el)) return;
    const tag = el.tagName;
    const heading = /^H([1-6])$/.exec(tag);
    if (heading) {
      push(`${'#'.repeat(Number(heading[1]))} ${inline(el).trim()}`, el);
      return;
    }
    if (tag === 'TABLE') {
      push(tableToMarkdown(el), el);
      return;
    }
    if (tag === 'PRE') {
      push(`\`\`\`\n${(el.textContent || '').replace(/\n+$/, '')}\n\`\`\``, el);
      return;
    }
    if (tag === 'HR') {
      push('---', el);
      return;
    }
    if (tag === 'BLOCKQUOTE') {
      const quoted = inline(el).trim();
      if (quoted)
        push(
          quoted
            .split('\n')
            .map((line) => `> ${line}`)
            .join('\n'),
          el
        );
      return;
    }
    if (tag === 'UL' || tag === 'OL') {
      push(listLines(el, listDepth).join('\n'), el);
      return;
    }
    // A block of mixed content: its inline runs become paragraphs, its blocks recurse.
    let run = '';
    const flush = () => {
      if (run.trim()) push(run, el);
      run = '';
    };
    for (const child of Array.from(el.childNodes)) {
      if (child.nodeType === 1) {
        const childEl = child as Element;
        const isBlock =
          BLOCK.has(childEl.tagName) ||
          /^(H[1-6]|TABLE|PRE|HR|BLOCKQUOTE|UL|OL|LI)$/.test(childEl.tagName);
        if (isBlock) {
          flush();
          walk(childEl, listDepth);
          continue;
        }
      }
      run += inline(child);
    }
    flush();
  };

  if (root) walk(root, 0);
  return { text: blocks.join('\n\n'), truncated };
}

/**
 * The function as source, for `Runtime.callFunctionOn` in the agent's world, with the
 * protected-field rule in it. A page whose rule cannot be asked gives no text at all.
 */
export const READ_AS_MARKDOWN_FUNCTION = `function (maxChars) {
  const rule = ${PROTECTED_FIELD_WORLD};
  if (this && this.nodeType === 1 && rule.check(this)) return { text: '', truncated: false };
  const found = new Set(rule.scan().elements);
  return (${readAsMarkdown.toString()}).call(this, maxChars, (el) => found.has(el), rule.hider());
}`;
