import type { ReactNode } from 'react';
import { cn } from '../../../utils';
import { FileX, Lock } from '../../icons/app-icons';
import { Disclosure } from '../../ui/disclosure';
import { PREVIEW_COPY } from '../copy';

/**
 * What stands where a place could not be shown (#36): an icon, a short title for a file, and the
 * message. The main process has already put the errno codes into words (utils/artifactFileErrors.ts).
 * A figure or a view has no `path`, and then the message says it alone.
 */
export function ArtifactErrorState({
  message,
  path,
  code,
  action,
}: {
  message: string;
  path?: string;
  code?: string;
  /** The one thing that helps, under the message. */
  action?: ReactNode;
}) {
  const Icon = code === 'EACCES' || code === 'EPERM' ? Lock : FileX;
  const { line, folded } = errorStateLine(message);
  // An error stays visible (principle 2): the icon, the title and the first
  // sentence of the message. The path is a machine string, so it is the title's
  // tooltip. A long message (a library's own error, a raw errno string) keeps
  // that sentence in view, clamped to two lines, and folds the whole text under
  // Details (owner, 2026-11-13: one line up front, the rest folded).
  return (
    <div data-testid="artifact-error-state" className="br-preview-state">
      <Icon className="h-5 w-5 text-text-muted" aria-hidden="true" />
      {path !== undefined && (
        <div className="text-label text-text-default" title={path}>
          {PREVIEW_COPY.fileNotAvailable}
        </div>
      )}
      <p
        className={cn(
          'br-preview-state__line text-body text-text-muted',
          folded && 'line-clamp-2 [overflow-wrap:anywhere]'
        )}
      >
        {line}
      </p>
      {folded && (
        <Disclosure label={ERROR_DETAILS_LABEL}>
          <p
            data-testid="artifact-error-details"
            className="br-preview-state__line whitespace-pre-wrap text-left text-supporting text-text-muted [overflow-wrap:anywhere]"
          >
            {message}
          </p>
        </Disclosure>
      )}
      {action}
    </div>
  );
}

/** The disclosure under a long error message. */
export const ERROR_DETAILS_LABEL = 'Details';

/** Up to this, an error message is the state's line as it is; past it, its first sentence is. */
const ERROR_LINE_MAX = 120;

/**
 * The line an error state shows of its message: the whole message when it is short (every
 * message Biorouter writes itself, such as "This file was moved, renamed, or deleted, so it
 * can't be previewed anymore."), otherwise its first line cut at its first sentence, with
 * `folded` set so the whole text goes under a disclosure.
 */
function errorStateLine(message: string): { line: string; folded: boolean } {
  const whole = message.trim();
  if (whole.length <= ERROR_LINE_MAX) return { line: whole, folded: false };
  const firstLine = (whole.split(/\r?\n/, 1)[0] ?? '').trim();
  const end = firstLine.search(/[.!?](\s|$)/);
  return { line: end >= 0 ? firstLine.slice(0, end + 1) : firstLine, folded: true };
}
