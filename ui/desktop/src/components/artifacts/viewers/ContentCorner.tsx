import type { ReactNode } from 'react';
import './viewers.css';

/**
 * What a viewer says beside its content, never in the bar: the page a person is on, the sheet, the
 * zoom (panel.md 8.1). Quiet pills in the bottom right corner, the same for every kind. The
 * viewer's root is `.br-viewer`, which they are placed in.
 */
export function ContentCorner({ children }: { children: ReactNode }) {
  return <div className="br-content-corner">{children}</div>;
}

export function CornerPill({ children }: { children: ReactNode }) {
  return <div className="br-corner-pill">{children}</div>;
}

/** One line of words in a pill. `count` for a number that changes in place. */
export function CornerText({
  count = false,
  children,
  ...rest
}: {
  count?: boolean;
  children: ReactNode;
  role?: 'status';
  'data-testid'?: string;
}) {
  return (
    <span
      className={count ? 'br-corner-pill__text br-viewer-count' : 'br-corner-pill__text'}
      {...rest}
    >
      {children}
    </span>
  );
}
