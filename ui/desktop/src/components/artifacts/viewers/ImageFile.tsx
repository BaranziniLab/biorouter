import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { toastError } from '../../../toasts';
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from '../../ui/context-menu';
import type { ArtifactFilePreview } from '../artifactTypes';
import { imageSourceForPreview } from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import type { BarSpec } from '../panel/barSpec';
import { AREA_COPY } from '../panel/useAreaSelection';
import { ContentCorner, CornerPill, CornerText } from './ContentCorner';
import { askAboutPicture, copyPicture } from './shownPicture';
import { ArtifactErrorState } from './StateMessage';
import { useViewerBar } from './viewerBar';
import { VIEWER_COPY } from './viewerCopy';
import { useKeptView } from './viewerEntry';

const MAX_TIFF_DIMENSION = 8_192;
const MAX_TIFF_PIXELS = 32_000_000;
const MAX_TIFF_RGBA_BYTES = 128_000_000;

export function safeTiffDimensions(page: { width: number; height: number }) {
  const { width, height } = page;
  if (
    !Number.isSafeInteger(width) ||
    !Number.isSafeInteger(height) ||
    width <= 0 ||
    height <= 0 ||
    width > MAX_TIFF_DIMENSION ||
    height > MAX_TIFF_DIMENSION
  ) {
    throw new Error('TIFF dimensions exceed the safe preview limit.');
  }
  const pixels = width * height;
  const rgbaBytes = pixels * 4;
  if (pixels > MAX_TIFF_PIXELS || rgbaBytes > MAX_TIFF_RGBA_BYTES) {
    throw new Error('TIFF dimensions exceed the safe preview limit.');
  }
  return { width, height, rgbaBytes };
}

/**
 * An image file. The image is the content, so it sits on the paper with a gutter: no tinted well
 * behind it, no radius pretending it is a card. Fit shows it whole; 1:1 shows its real pixels and
 * scrolls. It fades in once decoded, never pops. It has no text to select, so a right click
 * anywhere on it offers what a selection would: Ask about it, Copy.
 */
export function ImageFilePreview({
  file: preview,
  sessionId,
}: {
  file: Extract<ArtifactFilePreview, { kind: 'image' }>;
  /** The chat Ask about it attaches to. Without one there is nothing to ask. */
  sessionId?: string;
}) {
  // The src is derived in an effect, not inline, because a large image arrives
  // as bytes and becomes a `blob:` URL that has to be revoked. Building it
  // during render would mint a fresh URL on every re-render and leak all but
  // the last.
  const [src, setSrc] = useState('');
  const [failed, setFailed] = useState(false);
  const [zoom = 'fit', setZoom] = useKeptView('zoom');
  const [naturalWidth, setNaturalWidth] = useState(0);
  const imageRef = useRef<HTMLImageElement>(null);
  const fit = zoom === 'fit' ? 'fit' : zoom === 1 ? 'actual' : 'zoom';

  const ready = src !== '' && !failed;
  const ask = useCallback(async () => {
    const image = imageRef.current;
    if (!image || !sessionId) return;
    const attached = await askAboutPicture(image, {
      sessionId,
      title: preview.title,
      path: preview.path,
      revision: preview.revision,
    }).catch(() => false);
    if (!attached) {
      toastError({ title: VIEWER_COPY.couldNotAskPicture, msg: VIEWER_COPY.tryAgain });
    }
  }, [preview, sessionId]);
  useViewerBar(
    useMemo<BarSpec | null>(
      () =>
        ready
          ? {
              view: {
                value: fit,
                options: [
                  { value: 'fit', label: PREVIEW_COPY.fit },
                  { value: 'actual', label: PREVIEW_COPY.actualSize },
                ],
                onChange: (next) => setZoom(next === 'actual' ? 1 : 'fit'),
              },
              copy: {
                label: VIEWER_COPY.copyPicture,
                run: () => copyPicture(preview.path, imageRef.current),
              },
              // The right click's, for the keyboard.
              more: sessionId
                ? [
                    {
                      id: 'ask',
                      action: 'ask',
                      label: VIEWER_COPY.askAboutPicture,
                      run: () => void ask(),
                    },
                  ]
                : undefined,
            }
          : null,
      [ask, fit, preview.path, ready, sessionId, setZoom]
    )
  );

  useEffect(() => {
    setFailed(false);
    let revoke: (() => void) | null = null;
    let cancelled = false;

    // TIFF has no decoder in any browser, so it is decoded here before display.
    // Done in the renderer, lazily, exactly like the four document renderers
    // beside it — the alternative was a daemon round-trip, which would give
    // image preview a failure mode (daemon down, no picture) that it does not
    // have today.
    if (preview.mimeType === 'image/tiff' && preview.bytes) {
      const bytes = preview.bytes;
      void import('utif2')
        .then(async (UTIF) => {
          if (cancelled) return;
          const pages = UTIF.decode(bytes);
          if (!pages.length) throw new Error('no pages');
          // The first page only. Multi-page TIFF is real in microscopy and
          // deserves a page control; showing page 1 is the honest first step,
          // not a claim to have handled the stack.
          const { width, height, rgbaBytes } = safeTiffDimensions(pages[0]);
          UTIF.decodeImage(bytes, pages[0]);
          const rgba = UTIF.toRGBA8(pages[0]);
          if (rgba.byteLength !== rgbaBytes) throw new Error('invalid decoded pixel data');
          const canvas = document.createElement('canvas');
          canvas.width = width;
          canvas.height = height;
          const ctx = canvas.getContext('2d');
          if (!ctx) throw new Error('no 2d context');
          ctx.putImageData(
            new ImageData(new Uint8ClampedArray(rgba), canvas.width, canvas.height),
            0,
            0
          );
          const blob = await new Promise<Blob | null>((resolve) =>
            canvas.toBlob(resolve, 'image/png')
          );
          canvas.width = 0;
          canvas.height = 0;
          if (!blob || cancelled) return;
          const url = URL.createObjectURL(blob);
          revoke = () => URL.revokeObjectURL(url);
          setSrc(url);
        })
        .catch(() => {
          if (!cancelled) setFailed(true);
        });
      return () => {
        cancelled = true;
        revoke?.();
        setSrc('');
      };
    }

    const source = imageSourceForPreview(preview);
    revoke = source.revoke;
    setSrc(source.src);
    return () => {
      cancelled = true;
      revoke?.();
      setSrc('');
    };
  }, [preview]);

  if (failed) {
    return (
      <ArtifactErrorState
        // By the time this renders the format was one we claim to handle —
        // natively, or through the TIFF decoder, or through the OS. So the
        // honest reading is a bad file, not a missing feature.
        message={PREVIEW_COPY.imageUndecodable}
        path={preview.path}
      />
    );
  }

  const copy = async () => {
    if (await copyPicture(preview.path, imageRef.current)) return;
    toastError({ title: VIEWER_COPY.couldNotCopyPicture, msg: VIEWER_COPY.tryAgain });
  };
  return (
    <div className="br-viewer">
      <ContextMenu>
        <ContextMenuTrigger asChild disabled={!ready}>
          <div
            className="br-preview-image"
            data-fit={fit}
            data-preview-scroller=""
            style={
              fit === 'zoom'
                ? ({ '--image-width': naturalWidth, '--image-zoom': zoom } as CSSProperties)
                : undefined
            }
          >
            {src ? (
              <img
                ref={imageRef}
                src={src}
                alt={preview.title}
                data-loaded="false"
                onLoad={(event) => {
                  const image = event.currentTarget;
                  image.dataset.loaded = 'true';
                  setNaturalWidth(image.naturalWidth || image.clientWidth);
                }}
                onError={() => setFailed(true)}
              />
            ) : null}
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent>
          {sessionId && (
            <ContextMenuItem action="ask" onSelect={() => void ask()}>
              {AREA_COPY.ask}
            </ContextMenuItem>
          )}
          <ContextMenuItem action="copy" onSelect={() => void copy()}>
            {AREA_COPY.copy}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
      {fit === 'zoom' && typeof zoom === 'number' && (
        <ContentCorner>
          <CornerPill>
            <CornerText count>{Math.round(zoom * 100)}%</CornerText>
          </CornerPill>
        </ContentCorner>
      )}
    </div>
  );
}
