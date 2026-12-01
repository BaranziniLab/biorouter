import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import { ExtensionConfigWarnings, MORE_WARNINGS_LABEL } from './ExtensionConfigWarnings';

const mocks = vi.hoisted(() => ({ warnings: [] as string[] | undefined }));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ extensionWarnings: mocks.warnings }),
}));

/** The daemon's text for both ids of the gptr rename configured (`both_ids_configured_notice`). */
const BOTH_IDS =
  "'gptragent' and 'gptr' are both configured: one extension installed twice, under its old id and its new one. Remove one to finish the rename. Until then each loads under its own id and keeps its own tool names, and a deny or an ask written for either one's tools applies to both.";

describe('ExtensionConfigWarnings', () => {
  beforeEach(() => {
    mocks.warnings = [];
  });

  it('shows nothing while the daemon reports no warning', () => {
    const { container } = render(<ExtensionConfigWarnings />);
    expect(container).toBeEmptyDOMElement();
    mocks.warnings = undefined;
    const again = render(<ExtensionConfigWarnings />);
    expect(again.container).toBeEmptyDOMElement();
  });

  /**
   * Both ids of a renamed extension configured is a standing condition the
   * person resolves on this page, so the one notice the daemon writes for it is
   * shown here, whole, as the note's sentence.
   */
  it('shows the notice for an extension configured under both its ids', () => {
    mocks.warnings = [BOTH_IDS];
    render(<ExtensionConfigWarnings />);

    const note = screen.getByTestId('extension-config-warnings');
    expect(note).toHaveTextContent('Remove one to finish the rename');
    expect(note).toHaveAttribute('role', 'status');
    expect(screen.queryByText(MORE_WARNINGS_LABEL)).toBeNull();
  });

  it('folds every warning after the first behind one disclosure', () => {
    mocks.warnings = [BOTH_IDS, "'legacy': SSE is unsupported, migrate to streamable_http"];
    render(<ExtensionConfigWarnings />);

    expect(screen.getByTestId('extension-config-warnings')).toHaveTextContent(
      'Remove one to finish the rename'
    );
    expect(screen.getByText(MORE_WARNINGS_LABEL)).toBeInTheDocument();
  });
});
