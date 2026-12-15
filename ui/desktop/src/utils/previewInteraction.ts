import { pointedWord } from './pointedText';
import { MAX_QUOTE_CHARS } from './quotedText';

export const PREVIEW_SELECTION_MESSAGE_TYPE = 'biorouter-preview-text-selection';

// This script runs inside an opaque-origin preview. It can suggest a selection,
// never attach it, copy it or send a question. The host treats all claims alike.
function selectionReporter(gesture: string) {
  return `(() => {
  if (window.parent === window) return;
  const gesture = '${gesture}';
  const type = '${PREVIEW_SELECTION_MESSAGE_TYPE}';
  const limit = ${MAX_QUOTE_CHARS};
  const pointedWord = (${pointedWord});
  const protectedControl = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [inert], [hidden]';

  function selected() {
    const selection = window.getSelection();
    if (!selection || !selection.rangeCount || selection.isCollapsed) return '';
    if (document.activeElement?.closest(protectedControl)) return '';
    return selection.toString();
  }

  function report(text, menu) {
    window.parent.postMessage({type, text: text.length <= limit ? text : null, length: text.length, menu, gesture: gesture || undefined}, '*');
  }

  function datum(target) {
    if (target instanceof HTMLCanvasElement) {
      const tip = window.Chart?.getChart?.(target)?.tooltip;
      if (tip?.opacity > 0 && Array.isArray(tip.body)) {
        return [tip.title, ...tip.body.map(row => row.lines), tip.footer]
          .flat().filter(line => typeof line === 'string' && line.trim()).join('\\n');
      }
    }
    if (!target.closest('svg, canvas, [role="img"], .fig-read')) return '';
    const shown = (selector) => [...document.querySelectorAll(selector)].filter(node => {
      const style = getComputedStyle(node);
      return node.getClientRects().length && style.visibility === 'visible' && Number(style.opacity) > 0;
    });
    const visible = shown('.tooltip,[role="tooltip"]');
    if (visible.length === 1) return visible[0].innerText || '';
    // What a figure of the shared runtime (figure.js) reads out, without the actions of a kept one:
    // a mark's lines, or the place on the axis and the value of every series there.
    const read = [...shown('.fig-foot'), ...shown('.fig-read > :not(button), .fig-at:not(.fig-foot)')];
    // A value beside its line stands without the line's name, which the figure writes on it.
    if (read.length) return read.map(node => [node.dataset.name, node.innerText].filter(Boolean).join(' ')).join('\\n').replace(/\\u00a0/g, ' ');
    return target.getAttribute('aria-label') || target.querySelector(':scope > title')?.textContent || '';
  }

  // The host's menu for a text, at the pointer or, from the keyboard, at what it is about.
  function open(event, text, x, y) {
    event.preventDefault();
    if (!text.trim()) return;
    if (!x && !y) {
      const selection = window.getSelection();
      const box = selection?.rangeCount && !selection.isCollapsed
        ? selection.getRangeAt(0).getBoundingClientRect()
        : event.target.getBoundingClientRect();
      x = Math.max(1, Math.min(window.innerWidth - 1, box.left + 1));
      y = Math.max(1, Math.min(window.innerHeight - 1, box.bottom - 1));
    }
    report(text, {x, y});
  }

  function select(range) {
    const selection = window.getSelection();
    if (!range || !selection) return '';
    selection.removeAllRanges();
    selection.addRange(range);
    return selected();
  }

  const asks = event => gesture && event.isTrusted && event.target instanceof Element && !event.target.closest(protectedControl);

  document.addEventListener('selectionchange', () => report(selected()));
  document.addEventListener('contextmenu', event => {
    if (!asks(event)) return;
    // A press on a link keeps what is selected elsewhere.
    const link = event.target.closest('a[href]');
    const selection = window.getSelection();
    const elsewhere = link && selection?.rangeCount && !selection.getRangeAt(0).intersectsNode(link);
    const text = !elsewhere && selected() || datum(event.target);
    if (text.trim()) open(event, text, event.clientX, event.clientY);
  }, true);
  // Neither a selection nor a chart's mark: the word under the pointer, or a whole link, unless
  // the page has a menu of its own for the click. Empty space opens nothing, and no system menu
  // either.
  window.addEventListener('contextmenu', event => {
    if (event.defaultPrevented || !asks(event)) return;
    const link = event.target.closest('a[href]');
    const range = link ? document.createRange() : pointedWord(document, event.clientX, event.clientY);
    if (link) range.selectNodeContents(link);
    open(event, select(range), event.clientX, event.clientY);
  });
  // A Mac sends no contextmenu for these keys.
  window.addEventListener('keydown', event => {
    const key = event.key === 'F10' ? event.shiftKey : event.key === 'ContextMenu' && !event.shiftKey;
    if (!key || event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented || !asks(event)) return;
    const text = selected() || datum(event.target) || (event.target === document.body ? '' : event.target.innerText || '');
    if (text.trim()) open(event, text, 0, 0);
  });
})()`;
}

export const PREVIEW_SELECTION_INSTALL = selectionReporter('');

// A report writes each of its figures into a sandboxed iframe of its own, with a few
// words ahead of everything in the figure's <head>. Add the reporter to those words, on
// the preview copy only. Do not rewrite arbitrary frame URLs, inspect panel HTML or
// change either sandbox policy. Each entry is a line of the report's own script, and
// that line with the reporter in it.
const panelHeads: [line: string, withScript: (script: string) => string][] = [
  // dashboard_template.html
  [
    `var head = '<script>window.__BR_VIZ_IN_REPORT__=true;'`,
    (script) => `var head = ${script} + '<script>window.__BR_VIZ_IN_REPORT__=true;'`,
  ],
  // A report stored before every figure drew with one runtime.
  [
    'function withReportTheme(docHtml) {\n    var tag = ',
    (script) => `function withReportTheme(docHtml) {\n    var tag = ${script} + `,
  ],
];

function forwardPanelSelection(gesture: string, panelGesture: string) {
  return `window.addEventListener('message', event => {
  if (!event.isTrusted) return;
  const data = event.data;
  if (data?.type !== '${PREVIEW_SELECTION_MESSAGE_TYPE}') return;
  const frame = document.activeElement;
  if (!(frame instanceof HTMLIFrameElement) || frame.contentWindow !== event.source ||
      !frame.matches('figure iframe[sandbox][srcdoc]')) return;
  const {type, text, length, menu} = data;
  if (data.gesture !== '${panelGesture}') return;
  if (!Number.isSafeInteger(length) || length < 0) return;
  if (length > ${MAX_QUOTE_CHARS} ? text !== null : typeof text !== 'string' || text.length !== length) return;
  if (menu === undefined) {
    window.parent.postMessage({type, text, length, gesture: '${gesture}'}, '*');
    return;
  }
  if (!Number.isFinite(menu?.x) || !Number.isFinite(menu?.y) || menu.x < 0 || menu.y < 0 ||
      menu.x >= frame.clientWidth || menu.y >= frame.clientHeight) return;
  const rect = frame.getBoundingClientRect();
  const x = rect.left + (frame.clientLeft + menu.x) * rect.width / frame.offsetWidth;
  const y = rect.top + (frame.clientTop + menu.y) * rect.height / frame.offsetHeight;
  if (document.elementFromPoint(x, y) !== frame) return;
  window.parent.postMessage({type, text, length, menu: {x, y}, gesture: '${gesture}'}, '*');
}, true);`;
}

// Issue a per-document gesture marker only when the bridge will run ahead
// of any report script. A nonstandard preamble keeps the toolbar fallback.
// The marker identifies the document. Its selection remains untrusted.
export function supportsPreviewGesture(html: string) {
  const prefix =
    /^\s*(?:<!doctype html>\s*)?(?:<html(?:\s+lang=["'][a-z0-9-]+["'])?\s*>\s*)?<head\s*>/i;
  return prefix.test(html);
}

export function previewInteractions(html: string, gesture?: string) {
  if (!gesture || !/^[0-9a-f]{32}$/.test(gesture) || !supportsPreviewGesture(html)) {
    return { html, install: PREVIEW_SELECTION_INSTALL };
  }
  const removeTag = 'document.currentScript.remove();';
  const install = removeTag + selectionReporter(gesture);
  const head = panelHeads.find(([line]) => html.includes(line));
  if (!head || !html.includes('id="autovis-panel-0"')) return { html, install };
  const panelGesture = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, '0')
  ).join('');
  const script = JSON.stringify(
    '<script>' + removeTag + selectionReporter(panelGesture) + '</script>'
  ).replace(/</g, '\\u003c');
  return {
    html: html.replace(head[0], () => head[1](script)),
    install: install + ';' + forwardPanelSelection(gesture, panelGesture),
  };
}
