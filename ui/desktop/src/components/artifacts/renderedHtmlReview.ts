const REQUEST = 'biorouter-preview-read-rendered';
const REPLY = 'biorouter-preview-rendered-text';
const MAX_TEXT_CHARS = 16_000; // Even six JSON bytes per character fit the workspace frame.
const MAX_LAYOUT_RETRY_FRAMES = 4;
const MAX_FALLBACK_NODES = 4_096;
const MAX_FALLBACK_TEXT_UNITS = MAX_TEXT_CHARS * 2;
const MAX_LAYOUT_PIXELS = 1_000_000;
const LAYOUT_LINE = /^([01]),(\d{1,7}),(\d{1,7}),(\d{1,7}),(\d{1,7})$/;
const MAX_LAYOUT_LINE_LENGTH = 1 + 4 * (1 + String(MAX_LAYOUT_PIXELS).length);

export type RenderedHtmlLayout = {
  viewportWidth: number;
  viewportHeight: number;
  scrollWidth: number;
  scrollHeight: number;
};

type RenderedHtmlSnapshot = {
  text: string;
  truncated: boolean;
  layout: RenderedHtmlLayout;
};

type OwnedFrame = {
  path: string;
  revision: string;
  documentId: string;
  loads: number;
};

const ownedFrames = new WeakMap<HTMLIFrameElement, OwnedFrame>();

export function renderedHtmlId(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, '0')
  ).join('');
}

export function registerRenderedHtmlFrame(
  frame: HTMLIFrameElement,
  path: string,
  revision: string,
  documentId: string
): void {
  ownedFrames.set(frame, { path, revision, documentId, loads: 0 });
}

export function markRenderedHtmlLoaded(frame: HTMLIFrameElement): void {
  const owned = ownedFrames.get(frame);
  if (owned) owned.loads += 1;
}

export function renderedHtmlInstall(documentId: string): string {
  return `(() => {
    const host = window.parent;
    const send = host.postMessage.bind(host);
    const readText = (limit) => {
      const body = document.body;
      if (!body) return { text: '', truncated: false };
      const style = getComputedStyle(body);
      if (style.display === 'none' || style.contentVisibility === 'hidden') {
        return { text: '', truncated: false };
      }
      // Without a rendered body box, innerText can expose raw source text.
      if (style.display !== 'contents' && style.visibility === 'visible' &&
          body.getClientRects().length) {
        const text = body.innerText || '';
        if (text) return { text: text.slice(0, limit), truncated: text.length > limit };
      }

      // A visibility:hidden ancestor can have visible descendants, and display:contents
      // can lay out direct text even though the parent has no box. Test each text range.
      const walker = document.createTreeWalker(body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      const range = document.createRange();
      let node = walker.firstChild();
      let visited = 0;
      let remaining = ${MAX_FALLBACK_TEXT_UNITS};
      let text = '';
      while (node && visited < ${MAX_FALLBACK_NODES} && remaining > 0) {
        visited += 1;
        if (node.nodeType === Node.TEXT_NODE && node.length > 0) {
          if (getComputedStyle(node.parentElement).visibility === 'visible') {
            const end = Math.min(remaining, node.length);
            remaining -= end;
            range.setStart(node, 0);
            range.setEnd(node, end);
            const box = range.getBoundingClientRect();
            if (box.width > 0 && box.height > 0) {
              const fragment = node.substringData(0, end).replace(/\\s+/g, ' ').trim();
              if (fragment) {
                text += (text ? ' ' : '') + fragment;
                if (text.length > limit) return { text: text.slice(0, limit), truncated: true };
              }
            }
            if (end < node.length) return { text, truncated: true };
          }
        } else if (node.nodeType === Node.ELEMENT_NODE &&
                   !node.matches('script, style, template, noscript')) {
          const childStyle = getComputedStyle(node);
          if (childStyle.display !== 'none' && childStyle.contentVisibility !== 'hidden') {
            const child = walker.firstChild();
            if (child) {
              node = child;
              continue;
            }
          }
        }

        node = walker.nextSibling();
        while (!node && walker.currentNode !== body) {
          walker.parentNode();
          if (walker.currentNode !== body) node = walker.nextSibling();
        }
      }
      return { text, truncated: node !== null };
    };
    window.addEventListener('message', (event) => {
      const request = event.data;
      if (event.source !== host || request?.type !== '${REQUEST}') return;
      const limit = Math.min(${MAX_TEXT_CHARS}, Math.max(0, request.maxChars | 0));
      const prefix = '${REPLY}:' + request.requestId + ':' + ${JSON.stringify(documentId)} + ':';
      const replyWhenLaidOut = (framesLeft) => {
        if (location.protocol !== 'about:' || location.pathname !== 'srcdoc' ||
            document.readyState !== 'complete') return;
        const root = document.documentElement;
        const viewportWidth = root.clientWidth;
        const viewportHeight = root.clientHeight;
        // The opaque srcdoc can finish loading before Chromium establishes its viewport.
        if (viewportWidth <= 0 || viewportHeight <= 0) {
          if (framesLeft > 0) requestAnimationFrame(() => replyWhenLaidOut(framesLeft - 1));
          return;
        }
        const scroller = document.scrollingElement || root;
        const { text, truncated } = readText(limit);
        const sizes = [viewportWidth, viewportHeight, scroller.scrollWidth, scroller.scrollHeight]
          .map((size) => Math.min(size, ${MAX_LAYOUT_PIXELS}));
        const layout = [truncated ? 1 : 0, ...sizes].join(',');
        send(prefix + layout + '\\n' + text, '*');
      };
      replyWhenLaidOut(${MAX_LAYOUT_RETRY_FRAMES});
    });
  })()`;
}

function parseSnapshot(
  reply: string,
  headerLength: number,
  limit: number
): RenderedHtmlSnapshot | null {
  const layoutEnd = reply.indexOf('\n', headerLength);
  if (
    layoutEnd < headerLength ||
    layoutEnd - headerLength > MAX_LAYOUT_LINE_LENGTH ||
    reply.length - layoutEnd - 1 > limit
  ) {
    return null;
  }

  const layoutLine = reply.slice(headerLength, layoutEnd);
  const fields = LAYOUT_LINE.exec(layoutLine);
  if (!fields || fields[0] !== layoutLine) return null;
  const [, truncated, ...sizes] = fields;
  const pixels = sizes.map(Number);
  if (pixels.some((value) => value > MAX_LAYOUT_PIXELS)) return null;
  const [viewportWidth, viewportHeight, scrollWidth, scrollHeight] = pixels;
  if (viewportWidth === 0 || viewportHeight === 0) return null;
  return {
    text: reply.slice(layoutEnd + 1).replace(/\p{Cs}/gu, '\uFFFD'),
    truncated: truncated === '1',
    layout: { viewportWidth, viewportHeight, scrollWidth, scrollHeight },
  };
}

/** The frame of the content in front, in a panel that is open. */
const CURRENT_FRAME =
  '[data-preview-open="true"] [data-preview-layer="current"] iframe[name="biorouter-artifact-preview"]';

export function renderedHtmlFrame(
  panel: HTMLElement,
  path: string,
  revision: string
): HTMLIFrameElement | undefined {
  return Array.from(panel.querySelectorAll<HTMLIFrameElement>(CURRENT_FRAME)).find((frame) => {
    const owned = ownedFrames.get(frame);
    return owned?.path === path && owned.revision === revision && owned.loads === 1;
  });
}

/** The revision of the page of `path` that the panel draws now, or null while it has none. */
export function renderedHtmlRevision(panel: HTMLElement, path: string): string | null {
  const frames = panel.querySelectorAll<HTMLIFrameElement>(CURRENT_FRAME);
  for (const frame of frames) {
    const owned = ownedFrames.get(frame);
    if (owned && owned.path === path && owned.loads === 1) return owned.revision;
  }
  return null;
}

export function requestRenderedHtml(
  panel: HTMLElement,
  path: string,
  revision: string,
  maxChars: number
): { result: Promise<RenderedHtmlSnapshot | null>; isCurrent: () => boolean } | null {
  const frame = renderedHtmlFrame(panel, path, revision);
  const sourceWindow = frame?.contentWindow;
  const owned = frame && ownedFrames.get(frame);
  if (!frame || !sourceWindow || !owned) return null;

  const isCurrent = () =>
    panel.isConnected &&
    frame.contentWindow === sourceWindow &&
    ownedFrames.get(frame) === owned &&
    renderedHtmlFrame(panel, path, revision) === frame;

  const requestId = renderedHtmlId();
  const limit = Math.min(maxChars, MAX_TEXT_CHARS);
  const replyPrefix = `${REPLY}:${requestId}:${owned.documentId}:`;
  const maxReplyLength = replyPrefix.length + MAX_LAYOUT_LINE_LENGTH + 1 + limit;
  const result = new Promise<RenderedHtmlSnapshot | null>((resolve) => {
    const finish = (snapshot: RenderedHtmlSnapshot | null) => {
      clearTimeout(timeout);
      window.removeEventListener('message', receive);
      resolve(snapshot);
    };
    const receive = (event: MessageEvent) => {
      if (event.source !== sourceWindow || event.origin !== 'null') return;
      const reply: unknown = event.data;
      // Delivery can already have allocated a structured clone. Validate the primitive
      // envelope before scanning it. The matching guest controls the DOM and can forge
      // the text and layout, so this report remains untrusted.
      if (
        typeof reply !== 'string' ||
        reply.length > maxReplyLength ||
        !reply.startsWith(replyPrefix)
      ) {
        return;
      }
      const snapshot = parseSnapshot(reply, replyPrefix.length, limit);
      if (snapshot) finish(isCurrent() ? snapshot : null);
    };
    const timeout = window.setTimeout(() => finish(null), 1_000);
    window.addEventListener('message', receive);
    try {
      sourceWindow.postMessage({ type: REQUEST, requestId, maxChars: limit }, '*');
    } catch {
      finish(null);
    }
  });
  return { result, isCurrent };
}
