import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react';
import type {
  PDFDocumentLoadingTask,
  PDFDocumentProxy,
  PDFPageProxy,
  RenderTask,
  TextLayer,
} from 'pdfjs-dist';
import { useThemeFamily, type ThemeFamily } from '../../contexts/ThemeContext';
import { useFontSize } from '../../hooks/useFontSize';
import { cn } from '../../utils';
import type { ArtifactFilePreview } from './artifactTypes';
import { DOCUMENT_FIDELITY_NOTES } from '../../utils/formatSupport';
import { ChevronDown } from '../icons/app-icons';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';
import { InfoTip } from '../ui/info-tip';
import { ArtifactFrame } from './ArtifactFrame';
import { sandboxedSurface } from './artifactUtils';
import { sandboxFontBody, sandboxFontStyles } from './previewFonts';
import { createPdfWorker } from '../../utils/pdfCompat';
import { PREVIEW_COPY } from './copy';
import { inertHtml, inertMarkup } from './inertHtml';
import { PreviewSkeleton } from './panel/panelControls';
import { ContentCorner, CornerPill, CornerText } from './viewers/ContentCorner';
import { selectFromMargin } from './viewers/pdfMarginDrag';
import { useShownPage } from './viewers/useShownPage';
import { pageEndRoom, pagesBoxStyle, useDocumentZoom } from './viewers/useDocumentZoom';
import { useFrameZoom, type FrameZoom } from './viewers/useFrameZoom';
import { useViewerBar } from './viewers/viewerBar';
import { VIEWER_COPY } from './viewers/viewerCopy';
import { useKeptScroll, useKeptView, type ScrollPlace } from './viewers/viewerEntry';
import { ZoomPill, zoomKeys } from './viewers/ZoomPill';
import { xlsxSheetNames } from './xlsxSheetNames';
import { ZoomablePreview } from './ZoomablePreview';

type DocumentFile = Extract<ArtifactFilePreview, { kind: 'document' }>;

type DocumentPreviewProps = {
  file: DocumentFile;
  resolvedTheme: 'light' | 'dark';
  isResizing: boolean;
};

/**
 * What a reader is told of a failure. A converter that trips over a file it does not know (a
 * workbook with no `<sheetViews>`, for xlsx-preview) throws JavaScript's own words, which say
 * nothing about the file.
 */
function failureOf(cause: unknown, sentence: string): string {
  const own =
    cause instanceof Error && !(cause instanceof TypeError || cause instanceof RangeError);
  return own && cause.message ? cause.message : sentence;
}

/** A renderer's failure, on the paper over whatever it left behind. Errors stay visible. */
function PreviewStatus({ message }: { message: string }) {
  return (
    <div className="br-preview-state absolute inset-0 bg-background-default">
      <p className="br-preview-state__line text-body text-text-muted">{message}</p>
    </div>
  );
}

/**
 * A renderer still working: the panel's one loading look (nothing for 200ms,
 * then three quiet lines), laid over the renderer's own box so it can keep
 * laying out underneath. It replaced "Rendering PDF" and its siblings.
 */
function PreviewRendering() {
  return (
    <div className="absolute inset-0 bg-background-default">
      <PreviewSkeleton />
    </div>
  );
}

/**
 * Every non-commercial renderer for Word, Excel and PowerPoint has the same blind spots. Naming
 * them is cheaper than a researcher concluding the file is corrupt because a deck's animations or
 * a document's table of contents did not survive: one glyph, the sentence on hover, on Tab and
 * read aloud. A PDF is drawn as it is, so it has none.
 */
function FidelityNote({ format }: { format: 'docx' | 'xlsx' | 'pptx' }) {
  return (
    <InfoTip
      label={PREVIEW_COPY.documentFormat[format]}
      help={DOCUMENT_FIDELITY_NOTES[format] ?? ''}
      data-testid="document-fidelity-note"
    />
  );
}

/**
 * Beside the document: its zoom while it is zoomed, and where the reader is (`Page 3 of 12`). One
 * page needs no number.
 */
function DocumentCorner({
  position,
  count,
  zoom,
  scrollRef,
  children,
}: {
  position: string;
  count: number;
  zoom: FrameZoom;
  scrollRef: RefObject<HTMLElement | null>;
  children?: ReactNode;
}) {
  return (
    <ContentCorner>
      <ZoomPill zoom={zoom} viewportRef={scrollRef} />
      {(count > 1 || children) && (
        <CornerPill>
          {count > 1 && (
            <CornerText count data-testid="document-position">
              {position}
            </CornerText>
          )}
          {children}
        </CornerPill>
      )}
    </ContentCorner>
  );
}

function releaseCanvasBackingStore(canvas: HTMLCanvasElement) {
  canvas.width = 0;
  canvas.height = 0;
}

type PdfTextLayerClass = typeof TextLayer;

/**
 * pdf.js's selection helper (`TextLayerBuilder` in web/pdf_viewer.mjs), for the
 * layers this panel draws. A layer being selected in gets `.selecting`, which
 * spreads its end marker over the page (preview-panel.css), so the pointer over
 * a margin extends the selection to the page's end. In a Chromium before 148
 * (Electron 39 is 142) the marker also moves to just after the selection's
 * moving end, which keeps the selection from jumping back to the page's start
 * as the pointer crosses the gap between pages.
 */
const pdfTextLayers = new Map<HTMLElement, HTMLElement>();
let pdfSelectionListeners: AbortController | null = null;

function resetPdfTextLayer(end: HTMLElement, layer: HTMLElement) {
  layer.append(end);
  end.style.width = '';
  end.style.height = '';
  end.style.userSelect = '';
  layer.classList.remove('selecting');
}

function selectionMovesTheMarker(layer: HTMLElement): boolean {
  if (getComputedStyle(layer).getPropertyValue('-moz-user-select') === 'none') return false;
  const brands = (
    navigator as Navigator & { userAgentData?: { brands: { brand: string; version: string }[] } }
  ).userAgentData?.brands;
  const chromium =
    brands?.find(({ brand }) => brand === 'Chromium')?.version ??
    /\bChrome\/(\d+)\b/.exec(navigator.userAgent)?.[1];
  return !chromium || parseInt(chromium, 10) < 148;
}

function listenForPdfSelection(ownerDocument: Document) {
  if (pdfSelectionListeners) return;
  const controller = new AbortController();
  pdfSelectionListeners = controller;
  const { signal } = controller;
  const resetAll = () => pdfTextLayers.forEach(resetPdfTextLayer);
  let pointerDown = false;
  let movesMarker: boolean | undefined;
  let previous: Range | null = null;
  ownerDocument.addEventListener('pointerdown', () => (pointerDown = true), { signal });
  ownerDocument.addEventListener(
    'pointerup',
    () => {
      pointerDown = false;
      resetAll();
    },
    { signal }
  );
  ownerDocument.defaultView?.addEventListener(
    'blur',
    () => {
      pointerDown = false;
      resetAll();
    },
    { signal }
  );
  ownerDocument.addEventListener('keyup', () => !pointerDown && resetAll(), { signal });
  ownerDocument.addEventListener(
    'selectionchange',
    (event) => {
      // `announcePdfSelection`: its words arrived, neither end moved.
      if (!event.isTrusted) return;
      const selection = ownerDocument.getSelection();
      if (!selection || selection.rangeCount === 0) {
        resetAll();
        return;
      }
      const active = new Set<HTMLElement>();
      for (let index = 0; index < selection.rangeCount; index++) {
        const range = selection.getRangeAt(index);
        for (const layer of pdfTextLayers.keys()) {
          if (range.intersectsNode(layer)) active.add(layer);
        }
      }
      for (const [layer, end] of pdfTextLayers) {
        if (active.has(layer)) layer.classList.add('selecting');
        else resetPdfTextLayer(end, layer);
      }
      const first = pdfTextLayers.keys().next().value;
      if (!first) return;
      movesMarker ??= selectionMovesTheMarker(first);
      if (!movesMarker) return;

      const range = selection.getRangeAt(0);
      const startMoved =
        previous !== null &&
        (range.compareBoundaryPoints(Range.END_TO_END, previous) === 0 ||
          range.compareBoundaryPoints(Range.START_TO_END, previous) === 0);
      let anchor: Node | null = startMoved ? range.startContainer : range.endContainer;
      if (anchor.nodeType === Node.TEXT_NODE) anchor = anchor.parentNode;
      if (!startMoved && range.endOffset === 0) {
        do {
          while (anchor && !anchor.previousSibling) anchor = anchor.parentNode;
          anchor = anchor?.previousSibling ?? null;
        } while (anchor && !anchor.childNodes.length);
      }
      const parent = anchor?.parentElement;
      const layer = parent?.closest<HTMLElement>('.textLayer');
      const end = layer ? pdfTextLayers.get(layer) : undefined;
      if (anchor && parent && layer && end) {
        end.style.width = layer.style.width;
        end.style.height = layer.style.height;
        end.style.userSelect = 'text';
        parent.insertBefore(end, startMoved ? anchor : anchor.nextSibling);
      }
      previous = range.cloneRange();
    },
    { signal }
  );
}

/** Adds a drawn layer to the helper; the returned function takes it out again. */
function trackPdfTextLayer(layer: HTMLElement): () => void {
  const end = layer.ownerDocument.createElement('div');
  end.className = 'endOfContent';
  layer.append(end);
  const controller = new AbortController();
  layer.addEventListener(
    'mousedown',
    (event) => {
      if (event.target === layer) selectFromMargin(event, layer);
      else layer.classList.add('selecting');
    },
    { signal: controller.signal }
  );
  pdfTextLayers.set(layer, end);
  listenForPdfSelection(layer.ownerDocument);
  return () => {
    controller.abort();
    pdfTextLayers.delete(layer);
    layer.classList.remove('selecting');
    if (pdfTextLayers.size === 0) {
      pdfSelectionListeners?.abort();
      pdfSelectionListeners = null;
    }
  };
}

/**
 * Whether the person's selection needs this page's text in the document: it
 * starts or ends there (a caret counts, it is where a Shift-click selects
 * from), or it runs over the page from one page of this PDF to another. A range
 * runs on over a page with no text and says nothing, so the quote would only
 * have fewer words in it. A selection with an end outside the PDF (Select all)
 * asks for no page that is not drawn anyway.
 */
function selectionNeedsPage(page: HTMLElement): boolean {
  const selection = page.ownerDocument.getSelection();
  if (!selection || selection.rangeCount === 0) return false;
  const range = selection.getRangeAt(0);
  const { startContainer, endContainer } = range;
  if (page.contains(startContainer) || page.contains(endContainer)) return true;
  const pages = page.parentElement;
  return (
    pages !== null &&
    pages.contains(startContainer) &&
    pages.contains(endContainer) &&
    range.intersectsNode(page)
  );
}

/**
 * Says the selection has changed when the words of a page it already covered
 * arrive. Neither end moved, so the browser says nothing, and the menu would
 * offer the text it read before them. Once for pages that arrive together.
 */
let pdfSelectionAnnouncement: ReturnType<typeof setTimeout> | undefined;
function announcePdfSelection(ownerDocument: Document) {
  clearTimeout(pdfSelectionAnnouncement);
  pdfSelectionAnnouncement = setTimeout(
    () => ownerDocument.dispatchEvent(new Event('selectionchange')),
    50
  );
}

const MAX_CANVAS_SIDE = 8192;
const MAX_CANVAS_PIXELS = 32_000_000;
/** Under this a page is a blur, and its shape is no page's. */
const MIN_PIXEL_RATIO = 0.75;

function pdfViewport(page: PDFPageProxy, availableWidth: number) {
  const natural = page.getViewport({ scale: 1 });
  return page.getViewport({ scale: Math.min(4096, availableWidth) / natural.width });
}

/** pdf.js sizes a text layer from this, the CSS pixels per PDF unit. */
function setPdfScale(pageBox: HTMLElement, viewport: ReturnType<typeof pdfViewport>) {
  pageBox.style.setProperty(
    '--total-scale-factor',
    String(viewport.scale * (viewport.userUnit || 1))
  );
}

function PdfPageCanvas({
  document,
  textLayerClass,
  pageNumber,
  pageCount,
  shape,
}: {
  document: PDFDocumentProxy;
  textLayerClass: PdfTextLayerClass;
  pageNumber: number;
  pageCount: number;
  /** The first page's height over its width, which is most often every page's. */
  shape: number;
}) {
  const wrapperRef = useRef<HTMLElement | null>(null);
  const pageRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const textLayerRef = useRef<HTMLDivElement | null>(null);
  const laidTextRef = useRef<{ page: PDFPageProxy; textLayer: TextLayer } | null>(null);
  const widthRef = useRef(0);
  const [availableWidth, setAvailableWidth] = useState(0);
  const [isNearViewport, setIsNearViewport] = useState(
    () => typeof IntersectionObserver === 'undefined'
  );
  const [isSelected, setIsSelected] = useState(false);
  const [pageHeight, setPageHeight] = useState<number | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [rendered, setRendered] = useState(false);

  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;

    const measure = (width: number) => setAvailableWidth(Math.max(0, Math.floor(width)));
    measure(wrapper.clientWidth);
    if (typeof ResizeObserver === 'undefined') return;

    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (entry) measure(entry.contentRect.width);
    });
    observer.observe(wrapper);
    return () => observer.disconnect();
  }, []);

  // A page is drawn while it is within 700px of the view, and freed past it.
  //
  // The root is the preview's own scroller. With the window as the root, the
  // scroller clips a page before the margin is measured, so the 700px never
  // applied and a page was drawn only once it was already on screen.
  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => setIsNearViewport(entries.some((entry) => entry.isIntersecting)),
      { root: wrapper.closest('.artifact-document-scroll'), rootMargin: '700px 0px' }
    );
    observer.observe(wrapper);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    const ownerDocument = wrapper.ownerDocument;
    const update = () => setIsSelected(selectionNeedsPage(wrapper));
    ownerDocument.addEventListener('selectionchange', update);
    return () => ownerDocument.removeEventListener('selectionchange', update);
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    if (!isNearViewport || availableWidth === 0) {
      releaseCanvasBackingStore(canvas);
      setRendered(false);
      return;
    }

    let cancelled = false;
    let page: PDFPageProxy | null = null;
    let renderTask: RenderTask | null = null;
    setRendered(false);
    setRenderError(null);

    void document
      .getPage(pageNumber)
      .then((nextPage) => {
        if (cancelled) return;
        page = nextPage;
        const viewport = pdfViewport(page, availableWidth);
        // A page zoomed past what one canvas may hold is drawn with fewer dots, never left out.
        const pixelRatio = Math.min(
          window.devicePixelRatio || 1,
          2,
          MAX_CANVAS_SIDE / viewport.width,
          MAX_CANVAS_SIDE / viewport.height,
          Math.sqrt(MAX_CANVAS_PIXELS / (viewport.width * viewport.height))
        );
        if (pixelRatio < MIN_PIXEL_RATIO) {
          throw new Error('Page dimensions exceed the safe preview limit.');
        }

        canvas.width = Math.floor(viewport.width * pixelRatio);
        canvas.height = Math.floor(viewport.height * pixelRatio);
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;
        setPageHeight(Math.floor(viewport.height));
        renderTask = page.render({
          canvas,
          viewport,
          transform: pixelRatio === 1 ? undefined : [pixelRatio, 0, 0, pixelRatio, 0, 0],
        });
        return renderTask.promise.then(() => {
          if (!cancelled) setRendered(true);
        });
      })
      .catch((cause: unknown) => {
        if (
          !cancelled &&
          !(cause instanceof Error && cause.name === 'RenderingCancelledException')
        ) {
          setRenderError(cause instanceof Error ? cause.message : 'Unknown rendering error');
        }
      });

    return () => {
      cancelled = true;
      renderTask?.cancel();
      page?.cleanup();
      releaseCanvasBackingStore(canvas);
    };
  }, [availableWidth, document, isNearViewport, pageNumber]);

  // A new width scales the same spans, so a selection in them survives a drag
  // of the panel's edge.
  useEffect(() => {
    widthRef.current = availableWidth;
    const laid = laidTextRef.current;
    if (!laid || !pageRef.current || availableWidth === 0) return;
    const viewport = pdfViewport(laid.page, availableWidth);
    setPdfScale(pageRef.current, viewport);
    laid.textLayer.update({ viewport });
  }, [availableWidth]);

  // The text, laid over the canvas in transparent ink (preview-panel.css). It
  // comes and goes with the canvas, except that the selection's own pages keep
  // it: their pictures are still freed, which is where the memory is.
  const needsText = (isNearViewport || isSelected) && availableWidth > 0;
  useEffect(() => {
    const wrapper = wrapperRef.current;
    const pageBox = pageRef.current;
    const layer = textLayerRef.current;
    if (!wrapper || !pageBox || !layer || !needsText) return;

    let cancelled = false;
    let textLayer: TextLayer | null = null;
    let untrack: (() => void) | null = null;
    void document
      .getPage(pageNumber)
      .then(async (page) => {
        const textContentSource = await page.getTextContent({ includeMarkedContent: true });
        if (cancelled) return;
        const viewport = pdfViewport(page, widthRef.current);
        setPdfScale(pageBox, viewport);
        setPageHeight(Math.floor(viewport.height));
        textLayer = new textLayerClass({ textContentSource, container: layer, viewport });
        laidTextRef.current = { page, textLayer };
        await textLayer.render();
        if (cancelled) return;
        untrack = trackPdfTextLayer(layer);
        if (selectionNeedsPage(wrapper)) announcePdfSelection(wrapper.ownerDocument);
      })
      .catch(() => {
        // A page whose text cannot be read is still a picture; a cancelled
        // layer was freed on purpose. Neither is worth a message.
      });

    return () => {
      cancelled = true;
      textLayer?.cancel();
      untrack?.();
      laidTextRef.current = null;
      layer.replaceChildren();
    };
  }, [document, needsText, pageNumber, textLayerClass]);

  return (
    <figure
      ref={wrapperRef}
      aria-label={`Page ${pageNumber} of ${pageCount}`}
      data-pdf-page={pageNumber}
      className="flex w-full shrink-0 justify-center"
      // A page that is not drawn yet stands at the height it will have, so the ones under it do not
      // move as it is, and a kept place is where it was.
      style={{ minHeight: pageHeight ?? (Math.floor(availableWidth * shape) || '48vh') }}
    >
      <div ref={pageRef} className={cn('br-pdf-page', renderError && 'hidden')}>
        <canvas
          ref={canvasRef}
          data-rendered={rendered ? 'true' : 'false'}
          // A page is a white sheet on the paper with a hairline edge (no shadow:
          // principle 8), faded in once pdf.js has drawn it (preview-panel.css).
          className="br-preview-page bg-white"
        />
        <div ref={textLayerRef} className="textLayer" />
      </div>
      {renderError && (
        <div className="br-preview-page flex min-h-48 w-full flex-col items-center justify-center gap-1 bg-background-default px-6 text-center text-body text-text-muted">
          <span>Could not render page {pageNumber}</span>
          <span className="text-supporting text-text-subtle">{renderError}</span>
        </div>
      )}
    </figure>
  );
}

/**
 * Where pdf.js finds its runtime assets, copied into `public/pdfjs/` by
 * `vite-plugins/pdfjsAssets.mts`.
 *
 * ⚠ **Every one of these must end in a trailing slash** — pdf.js throws
 * `Invalid factory url: "..." must include trailing slash.` rather than
 * degrading, so a missing slash is a hard failure at load.
 *
 * The one that actually matters day to day is `wasmUrl`: it carries the JPEG
 * 2000 and JBIG2 decoders, without which *scanned and medical PDFs* render with
 * their images silently missing. That was the shipped behaviour before this.
 */
function pdfAssetOptions() {
  const base = new URL('pdfjs/', window.document.baseURI).href;
  return {
    cMapUrl: `${base}cmaps/`,
    cMapPacked: true,
    standardFontDataUrl: `${base}standard_fonts/`,
    wasmUrl: `${base}wasm/`,
    iccUrl: `${base}iccs/`,
  };
}

/**
 * Total pixels pdf.js may decode for a single embedded image.
 *
 * ⚠ **pdf.js defaults this to `-1`, meaning unlimited**, and the page-level cap
 * above cannot stand in for it: that one reads the `viewport`, which comes from
 * the page's declared MediaBox — the *output* canvas — and says nothing about
 * the resolution of the image XObjects drawn onto it. A one-page PDF sized 612
 * x 792 can carry a `/Width 30000 /Height 30000` image over near-uniform data
 * in a few hundred KB; the page cap passes trivially and the worker allocates
 * ~3.6 GB decoding it before scaling down to 612px.
 *
 * 64 megapixels sits above the legitimate high-water mark this panel exists to
 * serve — a 600 DPI full-page scan is ~35 MP, and even 800 DPI is ~61 MP — while
 * capping one image's decode at ~256 MB of RGBA. Images past it are skipped by
 * pdf.js rather than failing the page.
 */
const PDF_MAX_IMAGE_PIXELS = 64_000_000;

function PdfPreview({ file, isResizing }: Pick<DocumentPreviewProps, 'file' | 'isResizing'>) {
  const [pdf, setPdf] = useState<{
    document: PDFDocumentProxy;
    textLayerClass: PdfTextLayerClass;
    shape: number;
  } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pageCount = pdf?.document.numPages ?? 0;
  const { page, stay } = useShownPage(scrollRef, '[data-pdf-page]', pageCount);
  const zoom = useDocumentZoom(scrollRef, stay);

  useEffect(() => {
    let cancelled = false;
    let loadingTask: PDFDocumentLoadingTask | null = null;
    let pdfWorker: Worker | null = null;
    let pdfjsModule: typeof import('pdfjs-dist/legacy/build/pdf.mjs') | null = null;
    const disposePdfRuntime = async () => {
      const task = loadingTask;
      const worker = pdfWorker;
      loadingTask = null;
      pdfWorker = null;
      await task?.destroy();
      worker?.terminate();
      if (pdfjsModule?.GlobalWorkerOptions.workerPort === worker) {
        pdfjsModule.GlobalWorkerOptions.workerPort = null;
      }
      // pdf.js keeps font measurements for its text layers between documents;
      // it frees them only when no layer is still being laid out.
      pdfjsModule?.TextLayer.cleanup();
    };
    setPdf(null);
    setError(null);

    void import('pdfjs-dist/legacy/build/pdf.mjs')
      .then((pdfjs) => {
        if (cancelled) return null;
        // `workerPort`, not `workerSrc`. Under `file://` the origin serializes
        // to "null", so pdf.js decides the worker is cross-origin and routes
        // `workerSrc` through a `blob:` wrapper — which the renderer's
        // `worker-src 'self'` forbids, killing every PDF in the packaged app
        // while working fine against the dev server. `workerPort` hands pdf.js
        // a Worker we constructed and never touches that path.
        pdfWorker = createPdfWorker();
        pdfjsModule = pdfjs;
        pdfjs.GlobalWorkerOptions.workerPort = pdfWorker;
        const task = pdfjs.getDocument({
          data: new Uint8Array(file.data.slice(0)),
          maxImageSize: PDF_MAX_IMAGE_PIXELS,
          ...pdfAssetOptions(),
        });
        loadingTask = task;
        return task.promise;
      })
      .then(async (nextDocument) => {
        if (!nextDocument || cancelled || !pdfjsModule) return;
        if (nextDocument.numPages > 500) {
          nextDocument.cleanup();
          throw new Error('This PDF has too many pages to preview safely.');
        }
        const textLayerClass = pdfjsModule.TextLayer;
        const { width, height } = (await nextDocument.getPage(1)).getViewport({ scale: 1 });
        if (cancelled) return;
        setPdf({ document: nextDocument, textLayerClass, shape: width > 0 ? height / width : 0 });
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          setError(failureOf(cause, 'Could not render this PDF.'));
        }
        void disposePdfRuntime();
      });

    return () => {
      cancelled = true;
      void disposePdfRuntime();
    };
  }, [file.data, file.path]);

  if (error) return <PreviewStatus message={error} />;
  if (!pdf) return <PreviewRendering />;
  const { document, textLayerClass, shape } = pdf;

  return (
    <div className="br-viewer relative h-full">
      <div
        ref={scrollRef}
        role="region"
        tabIndex={0}
        aria-label={`${file.title} PDF preview`}
        onKeyDown={zoomKeys(zoom)}
        className={cn(
          'artifact-document-scroll h-full overflow-auto',
          isResizing && 'pointer-events-none'
        )}
      >
        <div
          className="flex flex-col items-center gap-4 p-4"
          // The gutters (`p-4`) stay as they are.
          style={pagesBoxStyle(`calc((min(100%, 64rem) - 2rem) * ${zoom.percent / 100} + 2rem)`)}
        >
          {Array.from({ length: pageCount }, (_, index) => (
            <PdfPageCanvas
              key={index + 1}
              document={document}
              textLayerClass={textLayerClass}
              pageNumber={index + 1}
              pageCount={pageCount}
              shape={shape}
            />
          ))}
        </div>
      </div>
      <DocumentCorner
        position={VIEWER_COPY.page(page, pageCount)}
        count={pageCount}
        zoom={zoom}
        scrollRef={scrollRef}
      />
    </div>
  );
}

const WORD_PAGE = '.docx-wrapper > section.docx';
/** The wrapper's padding, left and right (main.css). */
const WORD_GUTTERS = 24;

/** Each page at the panel's width, never above its own size, times the zoom. */
export function fitWordPages(
  container: HTMLElement,
  // Match ResizeObserver's fractional width on zoom and reset. clientWidth rounds it.
  measuredWidth = Number.parseFloat(getComputedStyle(container).width) || container.clientWidth,
  percent = 100
) {
  const availableWidth = Math.max(0, measuredWidth - WORD_GUTTERS);
  let widest = 0;
  container.querySelectorAll<HTMLElement>(WORD_PAGE).forEach((page) => {
    page.style.removeProperty('zoom');
    const cachedWidth = Number(page.dataset.previewNaturalWidth);
    const naturalWidth = cachedWidth || page.getBoundingClientRect().width || page.offsetWidth;
    if (naturalWidth === 0 || availableWidth === 0) return;

    page.dataset.previewNaturalWidth = String(naturalWidth);
    const scale = Math.min(1, availableWidth / naturalWidth) * (percent / 100);
    page.dataset.previewScale = String(scale);
    page.style.setProperty('zoom', String(scale));
    widest = Math.max(widest, naturalWidth * scale);
  });
  // The pages are centred in the wrapper, so one wider than it would hang out on the left too,
  // where nothing scrolls to. Its room after the pages is padding: the wrapper is not the
  // scroller's own child, so a margin of its would not be scrolled to (`pageEndRoom`).
  const wrapper = container.querySelector<HTMLElement>('.docx-wrapper');
  if (!wrapper) return;
  const width = `${Math.ceil(widest) + WORD_GUTTERS}px`;
  const room = pageEndRoom(width);
  wrapper.style.minWidth = `max(100%, ${width} + ${room})`;
  wrapper.style.paddingInlineEnd = `calc(${WORD_GUTTERS / 2}px + ${room})`;
}

function WordPreview({ file }: Pick<DocumentPreviewProps, 'file'>) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rendered, setRendered] = useState(false);
  const [pageCount, setPageCount] = useState(0);
  const { page, stay } = useShownPage(scrollRef, WORD_PAGE, pageCount);
  const fit = useCallback((percent: number) => {
    if (containerRef.current) fitWordPages(containerRef.current, undefined, percent);
  }, []);
  const zoom = useDocumentZoom(scrollRef, stay, fit);
  const percentRef = useRef(zoom.percent);
  percentRef.current = zoom.percent;

  useEffect(() => {
    let cancelled = false;
    const container = containerRef.current;
    if (!container) return;
    let observer: ResizeObserver | null = null;

    setError(null);
    setRendered(false);
    setPageCount(0);
    container.replaceChildren();

    void import('docx-preview')
      .then(({ renderAsync }) =>
        renderAsync(file.data.slice(0), container, container, {
          breakPages: true,
          ignoreLastRenderedPageBreak: false,
          renderHeaders: true,
          renderFooters: true,
          renderFootnotes: true,
          renderEndnotes: true,
          useBase64URL: true,
        })
      )
      .then(() => {
        if (cancelled) return;
        fitWordPages(container, undefined, percentRef.current);
        if (typeof ResizeObserver !== 'undefined') {
          observer = new ResizeObserver((entries) => {
            const entry = entries[0];
            if (entry) fitWordPages(container, entry.contentRect.width, percentRef.current);
          });
          observer.observe(container);
        }
        setPageCount(container.querySelectorAll(WORD_PAGE).length);
        setRendered(true);
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          setError(failureOf(cause, 'Could not render this Word document.'));
        }
      });

    return () => {
      cancelled = true;
      observer?.disconnect();
      container.replaceChildren();
    };
  }, [file.data, file.path]);

  return (
    <div className="br-viewer">
      <div
        ref={scrollRef}
        role="region"
        tabIndex={0}
        aria-label={`${file.title} Word preview`}
        onKeyDown={zoomKeys(zoom)}
        className="artifact-document-scroll relative h-full overflow-auto"
      >
        <div
          ref={containerRef}
          data-rendered={rendered ? 'true' : 'false'}
          className="artifact-docx-preview min-h-full"
        />
      </div>
      {!rendered && !error && <PreviewRendering />}
      {error ? (
        <PreviewStatus message={error} />
      ) : (
        rendered && (
          <DocumentCorner
            position={VIEWER_COPY.page(page, pageCount)}
            count={pageCount}
            zoom={zoom}
            scrollRef={scrollRef}
          >
            <FidelityNote format="docx" />
          </DocumentCorner>
        )
      )}
    </div>
  );
}

/**
 * One sheet as a page: the renderer's markup with everything that runs, loads, links or submits
 * taken out (`inertHtml`), on the app's own surface.
 */
export function prepareSpreadsheetHtml(
  source: string,
  resolvedTheme: 'light' | 'dark',
  themeFamily: ThemeFamily,
  fontScale: number
) {
  const document = inertHtml(source);
  document.querySelectorAll<HTMLElement>('[style]').forEach((element) => {
    for (const property of ['color', 'backgroundColor'] as const) {
      const value = element.style[property];
      const opaqueValue = value.replace(
        /^rgba\((\d+),\s*(\d+),\s*(\d+),\s*0\)$/,
        'rgb($1, $2, $3)'
      );
      if (opaqueValue !== value) element.style[property] = opaqueValue;
    }
  });
  document.querySelectorAll<HTMLObjectElement>('object[type^="image/"][data]').forEach((object) => {
    const image = document.createElement('img');
    image.src = object.data;
    image.alt = '';
    image.setAttribute('style', object.getAttribute('style') ?? '');
    object.replaceWith(image);
  });

  // Literal hexes, not `var(--…)`: the frame's policy is `default-src 'none'`, so
  // this document cannot load the app stylesheet and a custom property would
  // resolve to nothing. `sandboxedSurface` supplies the ACTIVE FAMILY's values
  // — these were a fixed light/dark pair that painted every family Parchment.
  const surface = sandboxedSurface(themeFamily, resolvedTheme);
  const style = document.createElement('style');
  style.textContent = `
    ${sandboxFontStyles(themeFamily, source)}
    :root { color-scheme: ${resolvedTheme}; }
    html, body { min-height: 100%; }
    body {
      box-sizing: border-box;
      margin: 0;
      /* The last rows scroll clear of the pills over the corner. */
      padding-bottom: 48px;
      color: ${surface.foreground};
      background: ${surface.background};
      font-family: ${sandboxFontBody(themeFamily)};
      font-size: calc(14px * ${fontScale});
    }
    ::selection { background: ${surface.selection}; }
    table { background: ${surface.card}; }
    td { min-width: 4rem; }
    /* The renderer paints its row and column labels a fixed light blue and its
       grid #f0f0f0, which is a bright slab on a dark ground and a second palette
       on a light one. They take the panel's own scales instead: a quiet ground,
       12px muted ink, the family's hairline. The selectors out-rank the
       renderer's class rules (its styles come later in the document); a cell the
       WORKBOOK styled keeps its inline colour, border and font. */
    body table[class] tbody[class] { border-color: ${surface.border}; }
    body table[class] tbody[class] td { border-color: ${surface.border}; }
    body table[class] tbody[class] td.order {
      background: ${surface.fill};
      color: ${surface.muted};
      font-size: calc(12px * ${fontScale});
    }
  `;
  document.head.append(style);
  return inertMarkup(document);
}

/** The sheet a name means: the one called that, whatever its case, else the last one. */
function sheetIndex(names: string[], wanted: string | undefined): number {
  if (wanted === undefined) return 0;
  const exact = names.indexOf(wanted);
  if (exact >= 0) return exact;
  const plain = (name: string) => name.trim().toLocaleLowerCase();
  const found = names.findIndex((name) => plain(name) === plain(wanted));
  return found >= 0 ? found : Math.max(0, names.length - 1);
}

function SpreadsheetPreview({
  file,
  resolvedTheme,
  isResizing,
}: Pick<DocumentPreviewProps, 'file' | 'resolvedTheme' | 'isResizing'>) {
  const themeFamily = useThemeFamily();
  const { fontScale } = useFontSize();
  const [workbook, setWorkbook] = useState<{ sheets: string[]; names: string[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [wanted, setWanted] = useKeptView('sheet');
  const zoom = useFrameZoom();
  useViewerBar(useMemo(() => ({ more: zoom.actions }), [zoom.actions]));

  useEffect(() => {
    let cancelled = false;
    const blobUrls: string[] = [];
    setWorkbook(null);
    setError(null);

    void Promise.all([
      import('xlsx-preview').then(({ xlsx2Html }) =>
        xlsx2Html(file.data.slice(0), { output: 'string', separateSheets: true })
      ),
      // The workbook's own sheet names, read from its index: xlsx-preview returns the sheets
      // without them. If they cannot be read, the picker says "Sheet 1", "Sheet 2".
      xlsxSheetNames(file.data),
    ])
      .then(([sheets, names]) => {
        if (!Array.isArray(sheets) || !sheets.every((sheet) => typeof sheet === 'string')) {
          throw new Error('Could not read the workbook sheets.');
        }
        const sheetBlobUrls = sheets.flatMap((sheet) => sheet.match(/blob:[^"'\s<>]+/g) ?? []);
        if (cancelled) {
          for (const url of sheetBlobUrls) URL.revokeObjectURL(url);
          return;
        }
        blobUrls.push(...sheetBlobUrls);
        setWorkbook({
          sheets,
          names: sheets.map((_, index) => names?.[index]?.trim() || PREVIEW_COPY.sheet(index + 1)),
        });
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          setError(failureOf(cause, 'Could not render this workbook.'));
        }
      });

    return () => {
      cancelled = true;
      for (const url of blobUrls) URL.revokeObjectURL(url);
    };
  }, [file.data, file.path]);

  const names = workbook?.names ?? [];
  const active = sheetIndex(names, wanted);
  const activeName = names[active];
  const source = workbook?.sheets[active];
  const html = useMemo(
    () =>
      source === undefined
        ? null
        : prepareSpreadsheetHtml(source, resolvedTheme, themeFamily, fontScale),
    [fontScale, resolvedTheme, source, themeFamily]
  );

  // The entry keeps the sheet by its name, so the chat knows which one is in front.
  useEffect(() => {
    if (activeName !== undefined && activeName !== wanted) setWanted(activeName);
  }, [activeName, setWanted, wanted]);

  // Each sheet keeps its own place while the workbook is open; the entry keeps the front one's.
  const { initial, note } = useKeptScroll();
  const places = useRef(new Map<string, ScrollPlace>());
  const firstSheet = useRef<string | undefined>(undefined);
  firstSheet.current ??= activeName;
  const pick = (name: string) => {
    note(places.current.get(name) ?? { top: 0, left: 0 });
    setWanted(name);
  };

  if (error) return <PreviewStatus message={error} />;
  if (html === null || activeName === undefined) return <PreviewRendering />;

  return (
    <ZoomablePreview
      zoom={zoom}
      corner={
        <CornerPill>
          {names.length > 1 && (
            // One select named by the sheet, whatever the count.
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label={`${PREVIEW_COPY.sheetPicker}: ${activeName}`}
                  data-testid="artifact-sheet-picker"
                  className="br-preview-select"
                >
                  <span className="min-w-0 truncate">{activeName}</span>
                  <ChevronDown className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="max-h-[60vh] overflow-y-auto">
                <DropdownMenuRadioGroup
                  value={String(active)}
                  onValueChange={(value) => pick(names[Number(value)])}
                >
                  {names.map((name, index) => (
                    <DropdownMenuRadioItem key={index} value={String(index)}>
                      {name}
                    </DropdownMenuRadioItem>
                  ))}
                </DropdownMenuRadioGroup>
              </DropdownMenuContent>
            </DropdownMenu>
          )}
          <FidelityNote format="xlsx" />
        </CornerPill>
      }
    >
      <ArtifactFrame
        artifactKey={`sheet:${file.path}#${activeName}`}
        title={`${file.title}, ${activeName}`}
        html={html}
        prepared
        inert
        place="panel"
        hideTitle={false}
        isResizing={isResizing}
        initialScroll={
          places.current.get(activeName) ??
          (activeName === firstSheet.current ? initial : undefined)
        }
        onScroll={(at) => {
          places.current.set(activeName, at);
          note(at);
        }}
      />
    </ZoomablePreview>
  );
}

/**
 * The deck renders into `containerRef` and scrolls in `scrollRef`, and the two
 * must stay separate elements.
 *
 * ⚠ `@aiden0z/pptx-renderer` sizes every slide from its container's
 * `clientWidth` under `fitMode: 'contain'` — on open, on resize and in its
 * post-render correction — and `clientWidth` INCLUDES padding. With the gutter
 * on that same element each slide came out as wide as the whole panel: it
 * started after the left gutter and ran the right one off the edge, clipped and
 * scrolling sideways, with the slide labels off centre by the same amount. So
 * the gutter lives on the scroller (`.artifact-pptx-scroll` in main.css) and
 * the measured element carries no padding at all, which makes its `clientWidth`
 * exactly the width a slide may take and lets the library's `margin: 0 auto`
 * centre it.
 */
const SLIDE = '[data-slide-index]';

/** Past either, slides far from the view are not drawn: their pictures would fill the memory. */
const WHOLE_DECK_SLIDES = 60;
const WHOLE_DECK_BYTES = 40 * 1024 * 1024;
/** Where a zip file lists what is in it: its end. */
const ZIP_INDEX_BYTES = 1024 * 1024;

/** Whether every slide of the deck is drawn at once, from its own list of parts. */
export function drawsWhole(data: ArrayBuffer): boolean {
  if (data.byteLength > WHOLE_DECK_BYTES) return false;
  const index = new TextDecoder('latin1').decode(
    new Uint8Array(data, Math.max(0, data.byteLength - ZIP_INDEX_BYTES))
  );
  const slides = new Set(index.match(/ppt\/slides\/slide\d+\.xml/g));
  return slides.size > 0 && slides.size <= WHOLE_DECK_SLIDES;
}

function PowerPointPreview({ file }: Pick<DocumentPreviewProps, 'file'>) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rendered, setRendered] = useState(false);
  const [slideCount, setSlideCount] = useState(0);
  const { page: slide, stay } = useShownPage(scrollRef, SLIDE, slideCount);
  const zoom = useDocumentZoom(scrollRef, stay);

  useEffect(() => {
    const container = containerRef.current;
    const scroller = scrollRef.current;
    if (!container || !scroller) return;

    const abortController = new AbortController();
    let viewer: { destroy: () => void } | null = null;
    let drawn = false;
    setError(null);
    setRendered(false);
    setSlideCount(0);
    container.replaceChildren();

    void import('@aiden0z/pptx-renderer')
      .then(async ({ PptxViewer, RECOMMENDED_ZIP_LIMITS }) => {
        viewer = await PptxViewer.open(file.data.slice(0), container, {
          fitMode: 'contain',
          scrollContainer: scroller,
          zipLimits: RECOMMENDED_ZIP_LIMITS,
          lazyMedia: true,
          lazySlides: true,
          pdfjs: false,
          signal: abortController.signal,
          // A new width draws every slide again in an emptied box.
          onRenderStart: () => drawn && stay(),
          listOptions: {
            // A slide that is not drawn has no text, so a selection that runs over it would lose
            // its words. A deck of an ordinary length is drawn whole.
            windowed: !drawsWhole(file.data),
            initialSlides: 4,
            batchSize: 4,
            showSlideLabels: true,
          },
        });
        if (abortController.signal.aborted) return;
        drawn = true;
        setSlideCount(container.querySelectorAll(SLIDE).length);
        setRendered(true);
      })
      .catch((cause: unknown) => {
        if (!abortController.signal.aborted) {
          setError(failureOf(cause, 'Could not render this PowerPoint deck.'));
        }
      });

    return () => {
      abortController.abort();
      viewer?.destroy();
      container.replaceChildren();
    };
  }, [file.data, file.path, stay]);

  return (
    <div className="br-viewer">
      <div
        ref={scrollRef}
        role="region"
        tabIndex={0}
        aria-label={`${file.title} PowerPoint preview`}
        onKeyDown={zoomKeys(zoom)}
        className="artifact-document-scroll artifact-pptx-scroll h-full overflow-auto"
      >
        <div
          ref={containerRef}
          data-rendered={rendered ? 'true' : 'false'}
          className="artifact-pptx-preview"
          // The renderer draws each slide at the width of this box, its margins aside.
          style={pagesBoxStyle(`${zoom.percent}%`)}
        />
      </div>
      {!rendered && !error && <PreviewRendering />}
      {error ? (
        <PreviewStatus message={error} />
      ) : (
        rendered && (
          <DocumentCorner
            position={VIEWER_COPY.slide(slide, slideCount)}
            count={slideCount}
            zoom={zoom}
            scrollRef={scrollRef}
          >
            <FidelityNote format="pptx" />
          </DocumentCorner>
        )
      )}
    </div>
  );
}

/** PDF, Word, Excel and PowerPoint. They have no Copy of their own: a selection copies. */
export default function DocumentPreview({ file, resolvedTheme, isResizing }: DocumentPreviewProps) {
  if (file.format === 'xlsx') {
    return <SpreadsheetPreview file={file} resolvedTheme={resolvedTheme} isResizing={isResizing} />;
  }
  if (file.format === 'pdf') return <PdfPreview file={file} isResizing={isResizing} />;
  if (file.format === 'docx') return <WordPreview file={file} />;
  return <PowerPointPreview file={file} />;
}
