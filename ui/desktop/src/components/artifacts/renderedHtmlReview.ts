const REQUEST = 'biorouter-preview-read-rendered';
const REPLY = 'biorouter-preview-rendered-text';
const MAX_TEXT_CHARS = 16_000; // Even six JSON bytes per character fit the workspace frame.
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
    window.addEventListener('message', (event) => {
      const request = event.data;
      if (event.source !== host || request?.type !== '${REQUEST}' ||
          (location.protocol !== 'about:' || location.pathname !== 'srcdoc') || document.readyState !== 'complete') return;
      const root = document.documentElement;
      const scroller = document.scrollingElement || root;
      // Reading from the root retains visible descendants of a boxless or hidden body.
      // A root without a box can make innerText fall back to raw textContent.
      const text = root.getClientRects().length ? root.innerText || '' : '';
      const limit = Math.min(${MAX_TEXT_CHARS}, Math.max(0, request.maxChars | 0));
      const sizes = [root.clientWidth, root.clientHeight, scroller.scrollWidth, scroller.scrollHeight]
        .map((size) => Math.min(size, ${MAX_LAYOUT_PIXELS}));
      const prefix = '${REPLY}:' + request.requestId + ':' + ${JSON.stringify(documentId)} + ':';
      const layout = [text.length > limit ? 1 : 0, ...sizes].join(',');
      send(prefix + layout + '\\n' + text.slice(0, limit), '*');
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
  return {
    text: reply.slice(layoutEnd + 1).replace(/\p{Cs}/gu, '\uFFFD'),
    truncated: truncated === '1',
    layout: { viewportWidth, viewportHeight, scrollWidth, scrollHeight },
  };
}

export function renderedHtmlFrame(
  panel: HTMLElement,
  path: string,
  revision: string
): HTMLIFrameElement | undefined {
  return Array.from(
    panel.querySelectorAll<HTMLIFrameElement>(
      '[data-preview-open="true"] [data-preview-layer="current"] iframe[name="biorouter-artifact-preview"]'
    )
  ).find((frame) => {
    const owned = ownedFrames.get(frame);
    return owned?.path === path && owned.revision === revision && owned.loads === 1;
  });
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
