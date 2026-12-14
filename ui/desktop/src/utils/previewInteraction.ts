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
    if (!target.closest('svg, canvas, [role="img"]')) return '';
    const visible = [...document.querySelectorAll('.tooltip,[role="tooltip"]')].filter(node => {
      const style = getComputedStyle(node);
      return node.getClientRects().length && style.visibility === 'visible' && Number(style.opacity) > 0;
    });
    if (visible.length === 1) return visible[0].innerText || '';
    return target.getAttribute('aria-label') || target.querySelector(':scope > title')?.textContent || '';
  }

  document.addEventListener('selectionchange', () => report(selected()));
  document.addEventListener('contextmenu', event => {
    if (!gesture || !event.isTrusted || !(event.target instanceof Element) || event.target.closest(protectedControl)) return;
    const text = selected() || datum(event.target);
    if (!text.trim()) return;
    let x = event.clientX;
    let y = event.clientY;
    if (!x && !y) {
      const selection = window.getSelection();
      const box = selection?.rangeCount && !selection.isCollapsed
        ? selection.getRangeAt(0).getBoundingClientRect()
        : event.target.getBoundingClientRect();
      x = Math.max(1, Math.min(window.innerWidth - 1, box.left + 1));
      y = Math.max(1, Math.min(window.innerHeight - 1, box.bottom - 1));
    }
    event.preventDefault();
    report(text, {x, y});
  }, true);
})()`;
}

export const PREVIEW_SELECTION_INSTALL = selectionReporter('');

// Older dashboards hydrate base64 documents in their own sandboxed iframes.
// Extend the known local theme hook on the preview copy only. Do not rewrite
// arbitrary frame URLs, inspect panel HTML or change either sandbox policy.
const themeHook = String.raw`  function withReportTheme(docHtml) {
    var tag = '<script>window.__BR_VIZ_THEME__=' + JSON.stringify(BioRouterViz.theme) + ';<\/script>';`;

function forwardPanelSelection(gesture: string, panelGesture: string) {
  return `window.addEventListener('message', event => {
  if (!event.isTrusted) return;
  const data = event.data;
  if (data?.type !== '${PREVIEW_SELECTION_MESSAGE_TYPE}') return;
  const frame = document.activeElement;
  if (!(frame instanceof HTMLIFrameElement) || frame.contentWindow !== event.source ||
      !frame.matches('figure.panel iframe[sandbox][srcdoc]')) return;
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
  if (!html.includes('id="autovis-panel-0"') || !html.includes(themeHook)) return { html, install };
  const panelGesture = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, '0')
  ).join('');
  const script = JSON.stringify(
    '<script>' + removeTag + selectionReporter(panelGesture) + '</script>'
  ).replace(/</g, '\\u003c');
  return {
    html: html.replace(themeHook, () => themeHook + '\n    tag += ' + script + ';'),
    install: install + ';' + forwardPanelSelection(gesture, panelGesture),
  };
}
