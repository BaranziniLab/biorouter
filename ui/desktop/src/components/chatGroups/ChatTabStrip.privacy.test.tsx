import { describe, it, expect, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { ChatTabStrip, ChatTabStripProps } from './ChatTabStrip';
import { ChatTab } from './chatGroupsTypes';

// See SessionItem.test.tsx: this file deliberately never names the badge
// component, because Task 27's gate greps src/components for that name and
// expects an exact file list.

function tab(over: Partial<ChatTab> = {}): ChatTab {
  return {
    tabId: 'tab-1',
    sessionId: 's1',
    title: 'Cohort query',
    userSetName: false,
    ...over,
  };
}

function renderStrip(over: Partial<ChatTabStripProps> = {}) {
  const props: ChatTabStripProps = {
    tabs: [tab()],
    activeTabId: 'tab-1',
    runningSessionIds: [],
    onSelect: vi.fn(),
    onClose: vi.fn(),
    onReorder: vi.fn(),
    reserveTitlebar: false,
    ...over,
  };
  return { ...render(<ChatTabStrip {...props} />), props };
}

describe('ChatTabStrip — the privacy marking on the tab glyph', () => {
  it('marks a private chat, keyed by session id rather than by tab id', () => {
    renderStrip({ privacyTiers: { s1: 'private' } });
    expect(screen.getAllByTestId('chat-kind-icon')[0]).toHaveAttribute('data-privacy', 'private');
  });

  it('leaves a public chat unmarked on this dense surface', () => {
    renderStrip({ privacyTiers: { s1: 'public' } });
    expect(screen.getAllByTestId('chat-kind-icon')[0]).toHaveAttribute('data-privacy', 'public');
  });

  it('draws a tab with no known tier as not yet known — neither private nor public', () => {
    renderStrip();
    // ⚠ A tab the daemon has said nothing about is not a tab to claim
    // protection for, and it is not a tab to call Public either. This test
    // used to assert `public` here, and that pinned the defect measured on
    // 2026-09-14: a private chat's subagent tabs read Public for seconds after
    // every Settings round-trip and reload, while their own rows were read.
    const glyph = screen.getAllByTestId('chat-kind-icon')[0];
    expect(glyph).toHaveAttribute('data-privacy', 'unknown');
    expect(glyph.getAttribute('aria-label')).toBe('Chat, privacy not yet known');
  });

  /** With room for the whole title, the glyph's words are all the tooltip says. */
  it('says what a marked glyph means on hover, and nothing over an ordinary chat', async () => {
    const roomy = vi
      .spyOn(HTMLElement.prototype, 'getBoundingClientRect')
      .mockReturnValue(new DOMRect(0, 0, 196, 20));
    const hoverText = async (over: Partial<ChatTabStripProps>) => {
      const { unmount } = renderStrip(over);
      const button = screen.getByRole('tab');
      fireEvent.keyDown(document.body, { key: 'Tab' });
      fireEvent.focus(button);
      fireEvent.keyUp(document.body, { key: 'Tab' });
      await act(async () => {});
      const text = screen.queryByRole('tooltip')?.textContent ?? null;
      unmount();
      return text;
    };
    expect(await hoverText({ privacyTiers: { s1: 'private' } })).toBe('Private chat');
    expect(
      await hoverText({ privacyTiers: { s1: 'public' }, sessionTypes: { s1: 'terminal' } })
    ).toBe('Terminal chat');
    expect(await hoverText({ privacyTiers: { s1: 'public' } })).toBeNull();
    roomy.mockRestore();
  });

  it('reports only the fully visible active private icon and clears it on switch', () => {
    let visible!: (ratio: number) => void;
    const disconnect = vi.fn();
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(callback: ConstructorParameters<typeof IntersectionObserver>[0]) {
          visible = (ratio) =>
            callback(
              [
                {
                  isIntersecting: ratio > 0,
                  intersectionRatio: ratio,
                } as IntersectionObserverEntry,
              ],
              this as unknown as IntersectionObserver
            );
        }
        observe() {}
        disconnect = disconnect;
      }
    );
    try {
      const { props, rerender } = renderStrip({
        tabs: [tab(), tab({ tabId: 'tab-2', sessionId: 's2' })],
        privacyTiers: { s1: 'private', s2: 'private' },
      });
      const [first, second] = screen.getAllByTestId('chat-kind-icon');
      visible(1);
      expect(first).toHaveAttribute('data-lock-visible', 'true');
      expect(second).not.toHaveAttribute('data-lock-visible');
      visible(0.8);
      expect(first).not.toHaveAttribute('data-lock-visible');
      visible(1);
      rerender(<ChatTabStrip {...props} activeTabId="tab-2" />);
      expect(disconnect).toHaveBeenCalled();
      expect(first).not.toHaveAttribute('data-lock-visible');
      visible(1);
      expect(second).toHaveAttribute('data-lock-visible', 'true');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('survives hover and does not collide with the running dot', () => {
    renderStrip({ privacyTiers: { s1: 'private' }, runningSessionIds: ['s1'] });

    // Both indicators render at once — they answer different questions.
    expect(screen.getByLabelText('Running')).toBeInTheDocument();
    const glyph = screen.getAllByTestId('chat-kind-icon')[0];
    expect(glyph).toHaveAttribute('data-privacy', 'private');

    // The running pulse hides on hover so the close control can take its
    // slot. A privacy marker that vanishes exactly when you point at the tab is
    // not a privacy marker — the property survived the dot becoming a glyph.
    const glyphClass = glyph.getAttribute('class') ?? '';
    expect(glyphClass).not.toContain('hidden');
    expect(glyphClass.split(/\s+/)).not.toContain('br-tab__dot');
  });

  it('marks only the private tab when a strip mixes tiers', () => {
    renderStrip({
      tabs: [tab(), tab({ tabId: 'tab-2', sessionId: 's2', title: 'Public chat' })],
      privacyTiers: { s2: 'private' },
    });
    const priv = screen
      .getAllByTestId('chat-kind-icon')
      .filter((g) => g.getAttribute('data-privacy') === 'private');
    expect(priv).toHaveLength(1);
    expect(priv[0].closest('[data-tab-id]')).toHaveAttribute('data-tab-id', 'tab-2');
  });
});
