import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { ProviderLine } from './ProviderLine';
import { tierCopy } from './copy';
import { tierWords } from './tierWords';

/**
 * A row's tier and institution words (decision 10 as reversed: every action that sends a saved key
 * shows the provider, its tier and institution, and the address). Check all's list and a row's
 * inline confirm used to show only the name and the address, so a flat list of Public,
 * institutional and local rows carried no tier cue at all.
 */
describe('tierWords', () => {
  it('says Public for a public row, local or not', () => {
    expect(tierWords({ tier: 'public', local: false })).toBe(tierCopy.public);
    // A cloud tag through a loopback Ollama is local and Public: Ollama forwards it to ollama.com.
    expect(tierWords({ tier: 'public', local: true })).toBe('Public');
  });

  it('names the institution of a private row, by its published name or its id', () => {
    expect(
      tierWords({
        tier: 'private',
        local: false,
        institutions: [{ id: 'ucsf', display_name: 'UCSF' }],
      })
    ).toBe('Private · UCSF');
    expect(
      tierWords({
        tier: 'private',
        local: false,
        institutions: [
          { id: 'ucsf', display_name: 'UCSF' },
          { id: 'example-u', display_name: null },
        ],
      })
    ).toBe('Private · UCSF and example-u');
  });

  it('says a private local row runs on this machine, and a private row with no institution is Private', () => {
    expect(tierWords({ tier: 'private', local: true, institutions: [] })).toBe(
      'Private · On this machine'
    );
    expect(tierWords({ tier: 'private', local: false })).toBe(tierCopy.private);
  });
});

describe('ProviderLine with tier words', () => {
  it('puts the tier words and the address on one line, and the warning under them', () => {
    render(
      <ProviderLine
        tier="Private · UCSF"
        host="proxy.example.org"
        note="Sends your key to proxy.example.org, not api.example.org."
        testId="line"
      />
    );
    expect(screen.getByTestId('line-tier')).toHaveTextContent('Private · UCSF');
    expect(screen.getByTestId('line-address')).toHaveTextContent('proxy.example.org');
    expect(screen.getByTestId('line')).toHaveTextContent(
      'Private · UCSF · proxy.example.orgSends your key to proxy.example.org, not api.example.org.'
    );
  });

  it('warns in ink by default, and says a plain note in the address’s muted ink', () => {
    const { rerender } = render(
      <ProviderLine host="api.example.org" note="Sends a key." testId="line" />
    );
    expect(screen.getByTestId('line-warning')).toHaveClass('br-provider-line__warning');
    rerender(
      <ProviderLine host="api.example.org" note="Sends a key." warns={false} testId="line" />
    );
    expect(screen.queryByTestId('line-warning')).toBeNull();
    expect(screen.getByTestId('line-note')).toHaveClass('br-provider-line__note');
  });

  it('still draws the tier words for a target that sends no key to an address', () => {
    render(<ProviderLine tier="Public" host={null} note={null} testId="agent" />);
    expect(screen.getByTestId('agent-tier')).toHaveTextContent('Public');
    expect(screen.queryByTestId('agent-address')).toBeNull();
  });

  it('draws nothing with no tier words, no address and no warning', () => {
    const { container } = render(<ProviderLine host={null} note={null} />);
    expect(container).toBeEmptyDOMElement();
  });
});
