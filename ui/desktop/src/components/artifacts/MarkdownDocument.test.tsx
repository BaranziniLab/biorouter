import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ArtifactSource } from './artifactTypes';
import MarkdownDocument from './MarkdownDocument';

const linked: ArtifactSource = { kind: 'file', title: 'b.md', path: '/b.md' };
vi.mock('../MarkdownContent', () => ({
  default: ({
    content,
    demoteFirstHeading,
    onOpenArtifact,
  }: {
    content: string;
    demoteFirstHeading?: boolean;
    onOpenArtifact?: (artifact: ArtifactSource) => void;
  }) => (
    <button
      type="button"
      data-demoted={demoteFirstHeading}
      onClick={() => onOpenArtifact?.(linked)}
      onAuxClick={() => onOpenArtifact?.(linked)}
    >
      {content}
    </button>
  ),
}));

describe('MarkdownDocument front matter', () => {
  it('shows a subtitle when no title or other header fields exist', () => {
    render(
      <MarkdownDocument path="/report.md" text={'---\nsubtitle: Interim results\n---\nBody'} />
    );
    expect(screen.getByText('Interim results')).toBeInTheDocument();
    expect(screen.getByText('Body')).toBeInTheDocument();
  });

  // R Markdown opens with YAML. Unhandled, it became a stack of bold setext headings.
  it('lifts an R Markdown title, and folds the rest of its YAML closed', () => {
    render(
      <MarkdownDocument
        path="/methods.Rmd"
        text={
          '---\ntitle: "Methods"\nauthor: "Baranzini Lab"\nparams:\n  fdr: 0.05\n---\n\n# Reads\n'
        }
      />
    );
    expect(screen.getByRole('heading', { level: 1, name: 'Methods' })).toBeInTheDocument();
    expect(screen.getByText('Baranzini Lab')).toBeInTheDocument();
    const rest = screen.getByText('Front matter').closest('details')!;
    expect(rest.open).toBe(false);
    expect(rest).toHaveTextContent('fdr: 0.05');
    // The title is the front matter's, so the body's first heading steps down.
    expect(screen.getByText('# Reads')).toHaveAttribute('data-demoted', 'true');
  });
});

describe('a link in a document', () => {
  it.each([
    ['a click', {}, false],
    ['a ⌘-click', { metaKey: true }, true],
    ['a Ctrl-click', { ctrlKey: true }, true],
  ])('says whether %s asks for a new tab', (_how, keys, newTab) => {
    const onOpenArtifact = vi.fn();
    render(<MarkdownDocument path="/a.md" text="Body" onOpenArtifact={onOpenArtifact} />);
    fireEvent.click(screen.getByText('Body'), keys);
    expect(onOpenArtifact).toHaveBeenCalledExactlyOnceWith(linked, newTab);
  });

  it('takes the middle button for a new tab', () => {
    const onOpenArtifact = vi.fn();
    render(<MarkdownDocument path="/a.md" text="Body" onOpenArtifact={onOpenArtifact} />);
    fireEvent(
      screen.getByText('Body'),
      new MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 1 })
    );
    expect(onOpenArtifact).toHaveBeenCalledExactlyOnceWith(linked, true);
  });
});
