import { hasInvalidQuoteUnicode, INVALID_QUOTE_UNICODE, MAX_QUOTE_CHARS } from './quotedText';
import { PREVIEW_SELECTION_MESSAGE_TYPE } from './previewInteraction';
export { PREVIEW_SELECTION_MESSAGE_TYPE, PREVIEW_SELECTION_INSTALL } from './previewInteraction';

export type SelectedText = string | { error: string };
export type PreviewSelection = {
  text: SelectedText;
  preview?: PreviewDocument;
  menu?: { x: number; y: number };
};

const frameSelector = 'iframe[name="biorouter-artifact-preview"]';
const inactive = '[inert],[data-preview-layer="outgoing"],[data-preview-open="false"]';

// A WindowProxy and its iframe element both survive a document reload.
type PreviewDocument = { frame: HTMLIFrameElement };
const documents = new WeakMap<HTMLIFrameElement, { preview: PreviewDocument; gesture?: string }>();

function currentDocument(frame: HTMLIFrameElement) {
  const current = documents.get(frame);
  const gesture = frame.dataset.previewGesture;
  if (current && current.gesture === gesture) return current.preview;
  const preview = { frame };
  documents.set(frame, { preview, gesture });
  if (!current) frame.addEventListener('load', () => documents.delete(frame), { once: true });
  return preview;
}

export function previewZoom(
  root: HTMLElement,
  preview: PreviewDocument,
  forMenu: boolean
): number | null {
  const { frame } = preview;
  const zoom = Number(frame.closest<HTMLElement>('[data-preview-zoom]')?.dataset.previewZoom);
  const current = documents.get(frame);
  if (
    current?.preview !== preview ||
    !frame.isConnected ||
    current.gesture !== frame.dataset.previewGesture ||
    (forMenu && !isPreviewMenuFrame(root, frame)) ||
    !root.contains(frame) ||
    !frame.matches(frameSelector) ||
    frame.closest(inactive + ',[hidden],[data-active-group="false"]') ||
    !(zoom >= 50 && zoom <= 400 && zoom % 25 === 0)
  )
    return null;
  return zoom;
}

function isPreviewMenuFrame(root: HTMLElement, frame: HTMLIFrameElement) {
  return (
    frame.closest('[data-preview-open="true"]') === root &&
    frame.closest('[data-preview-layer="current"]') &&
    frame.matches('[srcdoc][sandbox="allow-scripts allow-downloads"][data-loaded="true"]')
  );
}

// A frame cannot vouch for a user gesture, its visible bounds or its zoom.
// Recheck on the host immediately before opening the menu.
export function previewMenuPoint(
  root: HTMLElement,
  preview: PreviewDocument,
  { x, y }: { x: number; y: number }
) {
  const { frame } = preview;
  const doc = frame.ownerDocument;
  const view = doc.defaultView;
  const zoom = previewZoom(root, preview, true);
  if (
    !view ||
    !zoom ||
    doc.activeElement !== frame ||
    !doc.hasFocus() ||
    doc.hidden ||
    frame.closest('[aria-hidden="true"]') ||
    view.navigator.userActivation?.isActive === false ||
    !Number.isFinite(x) ||
    !Number.isFinite(y) ||
    x < 0 ||
    y < 0 ||
    x >= frame.clientWidth ||
    y >= frame.clientHeight
  )
    return null;
  const rect = frame.getBoundingClientRect();
  const clientX = rect.left + ((frame.clientLeft + x) * zoom) / 100;
  const clientY = rect.top + ((frame.clientTop + y) * zoom) / 100;
  if (
    !(
      clientX >= 0 &&
      clientX < rect.right &&
      clientX < view.innerWidth &&
      clientY >= 0 &&
      clientY < rect.bottom &&
      clientY < view.innerHeight
    ) ||
    (doc.elementFromPoint && doc.elementFromPoint(clientX, clientY) !== frame)
  )
    return null;
  return { clientX, clientY };
}

/**
 * What this authenticates, and what it cannot.
 *
 * It authenticates the SENDER — the message must come from a live
 * `biorouter-artifact-preview` frame under `root`. It does NOT authenticate the
 * CLAIM: `data.text` is the frame's word for "what the user selected", and the
 * frame is an opaque-origin sandbox (`allow-scripts allow-downloads`, no
 * `allow-same-origin`), so the host cannot read its selection to check. Script
 * inside an artifact — whose content can include data the agent fetched from
 * somewhere else — can therefore report a selection the user never made, or one
 * whose text differs from what is on screen.
 *
 * ⚠ What makes that safe is NOT this function. It is that attaching requires a
 * host UI action AND that `QuotedTextChip` renders the quotation's full text, so
 * the person sees exactly what they are about to send before they send it. That
 * display is load-bearing, not decoration: it is pinned by
 * `ChatInput.references.test.tsx` asserting the chip's `textContent` contains
 * the quoted text. Shrinking the chip to a label would turn an unverified claim
 * into an invisible one.
 */
export function previewSelectionReport(
  root: HTMLElement,
  event: MessageEvent
): PreviewSelection | null {
  const data = event.data;
  if (
    !event.source ||
    !data ||
    data.type !== PREVIEW_SELECTION_MESSAGE_TYPE ||
    !Number.isSafeInteger(data.length) ||
    data.length < 0
  )
    return null;
  const frame = Array.from(root.querySelectorAll<HTMLIFrameElement>(frameSelector)).find(
    (candidate) => candidate.contentWindow === event.source
  );
  if (!frame || frame.closest(inactive)) return null;
  // A delayed selectionchange can arrive after srcdoc changes, even after
  // load. Unmarked legacy frames support only unmarked toolbar selections.
  const gesture = frame.dataset.previewGesture;
  if (data.gesture !== gesture || (gesture !== undefined && !/^[0-9a-f]{32}$/.test(gesture)))
    return null;
  const preview = frame.closest('[data-preview-zoom]') ? currentDocument(frame) : undefined;

  if (data.menu !== undefined) {
    const point = data.menu;
    if (
      !preview ||
      !gesture ||
      !point ||
      typeof point !== 'object' ||
      Array.isArray(point) ||
      typeof data.text !== 'string' ||
      data.text.length !== data.length ||
      data.length > MAX_QUOTE_CHARS ||
      !data.text.trim() ||
      hasInvalidQuoteUnicode(data.text) ||
      !previewMenuPoint(root, preview, point)
    )
      return null;
    return { text: data.text, preview, menu: { x: point.x, y: point.y } };
  }
  if (data.text === null && data.length > MAX_QUOTE_CHARS)
    return {
      preview,
      text: {
        error: `Select at most ${MAX_QUOTE_CHARS.toLocaleString()} characters; this selection has ${data.length.toLocaleString()}.`,
      },
    };
  if (
    typeof data.text !== 'string' ||
    data.text.length !== data.length ||
    data.length > MAX_QUOTE_CHARS
  )
    return null;
  return {
    preview,
    text: hasInvalidQuoteUnicode(data.text) ? { error: INVALID_QUOTE_UNICODE } : data.text,
  };
}

export function previewSelectionFromMessage(
  root: HTMLElement,
  event: MessageEvent
): SelectedText | null {
  const report = previewSelectionReport(root, event);
  return report && !report.menu ? report.text : null;
}

export function hasSelectedText(selection: SelectedText): boolean {
  return typeof selection !== 'string' || !!selection.trim();
}
