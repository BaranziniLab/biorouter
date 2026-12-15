import { useRef } from 'react';
import { useTransientValue } from '../../../hooks/useTransientFlag';
import { cn } from '../../../utils';
import { copyToClipboard } from '../../../utils/clipboard';
import { AlertTriangle, Check, Copy } from '../../icons/app-icons';
import { SegmentedControl } from '../../ui/segmented-control';
import { PREVIEW_COPY } from '../copy';
import { PreviewIconButton } from '../PreviewBar';

export function CopyButton({ text }: { text: string }) {
  // `failed` is shown, never swallowed: a refused write used to leave the label
  // alone, so a Copy that copied nothing looked exactly like one that worked.
  // Icon-only now (spec 3.8): Copy, then Check; a failure turns the glyph into a
  // warning and its tooltip says what to do. The outcome is also announced.
  const [outcome, markOutcome] = useTransientValue<'copied' | 'failed'>(1600);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const failed = outcome === 'failed';

  return (
    <>
      <PreviewIconButton
        ref={buttonRef}
        compact
        label={PREVIEW_COPY.copy}
        hint={failed ? PREVIEW_COPY.copyFailed : undefined}
        data-testid="artifact-copy"
        data-outcome={outcome ?? undefined}
        onClick={async () => {
          // The shared path (utils/clipboard.ts): retried, then copied through the
          // document's own selection, whose hidden textarea goes in the bar.
          const copied = await copyToClipboard(text, buttonRef.current?.parentElement ?? null);
          markOutcome(copied ? 'copied' : 'failed');
        }}
        className={cn(failed ? 'text-text-warning' : 'text-text-muted')}
      >
        {outcome === 'copied' ? (
          <Check className="h-3.5 w-3.5" aria-hidden="true" />
        ) : failed ? (
          <AlertTriangle className="h-3.5 w-3.5" aria-hidden="true" />
        ) : (
          <Copy className="h-3.5 w-3.5" aria-hidden="true" />
        )}
      </PreviewIconButton>
      <span role="status" data-testid="artifact-copy-status" className="sr-only">
        {outcome === 'copied' ? PREVIEW_COPY.copied : failed ? PREVIEW_COPY.copyFailedShort : ''}
      </span>
    </>
  );
}

/**
 * The view switch every renderable kind shares (spec 2.6, 3.8): the one
 * `SegmentedControl`, never a bespoke bordered pair.
 */
export function ViewSwitch<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: ReadonlyArray<{ value: T; label: string }>;
  onChange: (value: T) => void;
}) {
  return (
    <SegmentedControl
      aria-label={PREVIEW_COPY.viewLabel}
      data-testid="artifact-view-switch"
      value={value}
      onValueChange={onChange}
      options={options}
      className="br-preview-view-switch"
    />
  );
}
