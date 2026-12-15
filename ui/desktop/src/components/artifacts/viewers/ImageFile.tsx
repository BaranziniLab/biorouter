import { useEffect, useState } from 'react';
import { formatBytes } from '../artifactIdentity';
import type { ArtifactFilePreview } from '../artifactTypes';
import { imageSourceForPreview } from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import { PreviewBarActions, PreviewBarMeta } from '../PreviewBar';
import { ViewSwitch } from './BarControls';
import { ArtifactErrorState } from './StateMessage';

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

export function ImageFilePreview({
  file: preview,
}: {
  file: Extract<ArtifactFilePreview, { kind: 'image' }>;
}) {
  // The src is derived in an effect, not inline, because a large image arrives
  // as bytes and becomes a `blob:` URL that has to be revoked. Building it
  // during render would mint a fresh URL on every re-render and leak all but
  // the last.
  const [src, setSrc] = useState('');
  const [failed, setFailed] = useState(false);
  const [fit, setFit] = useState<'fit' | 'actual'>('fit');
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null);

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

  const meta = [
    natural ? `${natural.width}×${natural.height}` : null,
    preview.size !== undefined ? formatBytes(preview.size) : null,
  ]
    .filter(Boolean)
    .join(' · ');

  // The image is the content, so it sits on the paper with a gutter — no tinted
  // well behind it, no radius pretending it is a card. Fit shows it whole; 1:1
  // shows its real pixels and scrolls. It fades in once decoded, never pops.
  return (
    <>
      <PreviewBarMeta>
        {meta && <span data-testid="artifact-strip-count">{meta}</span>}
      </PreviewBarMeta>
      <PreviewBarActions>
        <ViewSwitch
          value={fit}
          options={[
            { value: 'fit' as const, label: PREVIEW_COPY.fit },
            { value: 'actual' as const, label: PREVIEW_COPY.actualSize },
          ]}
          onChange={setFit}
        />
      </PreviewBarActions>
      <div className="br-preview-image" data-fit={fit}>
        {src ? (
          <img
            src={src}
            alt={preview.title}
            data-loaded="false"
            onLoad={(event) => {
              const image = event.currentTarget;
              image.dataset.loaded = 'true';
              if (image.naturalWidth > 0) {
                setNatural({ width: image.naturalWidth, height: image.naturalHeight });
              }
            }}
            onError={() => setFailed(true)}
          />
        ) : null}
      </div>
    </>
  );
}
