import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

/**
 * The kind glyph's privacy statement when the tier is NOT known.
 *
 * Measured 2026-09-14 on the 1.90.4 release candidate (main 1038a113): a
 * private chat's subagent tabs drew `data-privacy="public"` for ~0.5 s after a
 * Settings round-trip (3.2 s on the tester's machine) and ~1.5 s after a
 * reload, then flipped to private once their `metadata_only` reads answered.
 * The tier maps upstream already kept "no opinion" apart from Public; this
 * component folded the two back together with `effectiveTier ?? 'public'`.
 *
 * NOTE: like the other glyph suites, this file never names the badge
 * component — Task 27's gate greps src/components for that name.
 */

let tiersEnabled = true;
vi.mock('../ConfigContext', () => ({
  usePrivacyTiersEnabled: () => tiersEnabled,
}));

import { ChatKindIcon } from './ChatKindIcon';

const SUBAGENT = { name: 'Subagent: Reply with ALPHA', session_type: 'sub_agent' };
const PLAIN = { name: 'Cohort query' };

describe('ChatKindIcon — a tier nobody has read is not Public', () => {
  it('draws a subagent with no tier as unknown, not public', () => {
    tiersEnabled = true;
    render(<ChatKindIcon session={SUBAGENT} />);
    const glyph = screen.getByTestId('chat-kind-icon');
    expect(glyph).not.toHaveAttribute('data-privacy', 'public');
    expect(glyph).toHaveAttribute('data-privacy', 'unknown');
    expect(glyph).toHaveAttribute('data-chat-kind', 'subagent');
    expect(glyph.getAttribute('aria-label')).toBe('Subagent, privacy not yet known');
    // Not the private ink either: unknown claims nothing in either direction.
    expect(glyph.getAttribute('class') ?? '').not.toContain('text-text-accent');
  });

  it('draws a plain chat with no tier as unknown, in the unmarked shape', () => {
    tiersEnabled = true;
    const { unmount } = render(<ChatKindIcon session={PLAIN} tier={null} />);
    const unknown = screen.getByTestId('chat-kind-icon');
    expect(unknown).toHaveAttribute('data-privacy', 'unknown');
    expect(unknown.getAttribute('aria-label')).toBe('Chat, privacy not yet known');
    const unknownShape = unknown.innerHTML;
    unmount();

    // Same figure as public — a padlock is a claim, and this state makes none.
    render(<ChatKindIcon session={PLAIN} tier="public" />);
    expect(screen.getByTestId('chat-kind-icon').innerHTML).toBe(unknownShape);
  });

  it('still says public, promptly, for a chat a source has read as public', () => {
    tiersEnabled = true;
    render(<ChatKindIcon session={SUBAGENT} tier="public" />);
    const glyph = screen.getByTestId('chat-kind-icon');
    expect(glyph).toHaveAttribute('data-privacy', 'public');
    expect(glyph.getAttribute('aria-label')).toBe('Subagent');
  });

  it('still marks a private chat private', () => {
    tiersEnabled = true;
    render(<ChatKindIcon session={SUBAGENT} tier="private" />);
    const glyph = screen.getByTestId('chat-kind-icon');
    expect(glyph).toHaveAttribute('data-privacy', 'private');
    expect(glyph.getAttribute('aria-label')).toBe('Subagent, private');
    // Private is a SHAPE (the lock badge), never a coral body: an all-private
    // list used to be a wall of coral glyphs. The badge takes the same ink, by
    // authored CSS (asserted at the source below).
    expect(glyph.querySelector('.br-icon-lock-badge')).not.toBeNull();
    expect(glyph.getAttribute('class') ?? '').not.toContain('text-text-accent');
  });

  it('draws the lock badge on every kind when private, and on none otherwise', () => {
    tiersEnabled = true;
    const sessions = [
      { name: 'Cohort query' },
      { name: 'Renamed', acp: { client: 'Explorer' } },
      { name: 'Crew · #methods · Plot the counts' },
      { name: 'Worker', session_type: 'sub_agent' },
      { name: 'Nightly', session_type: 'scheduled' },
      { name: 'zsh', session_type: 'terminal' },
      { name: 'app:spec-002' },
      { name: 'Fork', diverged_from: 's0' },
      { name: 'Weekly refresh', origin: 'workflow' },
    ];
    for (const session of sessions) {
      for (const tier of ['private', 'public', undefined] as const) {
        const { unmount } = render(<ChatKindIcon session={session} tier={tier} />);
        const glyph = screen.getByTestId('chat-kind-icon');
        const badge = glyph.querySelector('.br-icon-lock-badge');
        expect(Boolean(badge), `${session.name} / ${tier}`).toBe(tier === 'private');
        // The pinned stroke weight sits on the root of every glyph, badged or not.
        expect(glyph.getAttribute('stroke-width'), session.name).toBe('1.25');
        unmount();
      }
    }
  });

  /** Two private rows on one page must not share a mask id. */
  it('gives every private glyph its own mask', () => {
    tiersEnabled = true;
    render(
      <>
        <ChatKindIcon session={PLAIN} tier="private" testId="a" />
        <ChatKindIcon session={PLAIN} tier="private" testId="b" />
      </>
    );
    const ids = ['a', 'b'].map((id) => screen.getByTestId(id).querySelector('mask')!.id);
    expect(ids[0]).toBeTruthy();
    expect(ids[0]).not.toBe(ids[1]);
  });

  /**
   * With the master switch off the glyph stands down entirely (DR-15). It used
   * to stand down to `public`, which is a tier statement too.
   */
  it('makes no tier statement at all when privacy tiers are switched off', () => {
    tiersEnabled = false;
    for (const tier of ['private', 'public', undefined] as const) {
      const { unmount } = render(<ChatKindIcon session={SUBAGENT} tier={tier} />);
      const glyph = screen.getByTestId('chat-kind-icon');
      expect(glyph).toHaveAttribute('data-privacy', 'off');
      expect(glyph.getAttribute('aria-label')).toBe('Subagent');
      expect(glyph.querySelector('.br-icon-lock-badge')).toBeNull();
      expect(glyph.getAttribute('class') ?? '').not.toContain('text-text-accent');
      unmount();
    }
    tiersEnabled = true;
  });
});

describe('a glyph explains itself on hover where its row has no tooltip', () => {
  const hover = async (session: object, tier?: 'public' | 'private', explained = true) => {
    vi.useFakeTimers();
    try {
      const view = render(<ChatKindIcon session={session} tier={tier} explained={explained} />);
      fireEvent.pointerMove(screen.getByTestId('chat-kind-icon'), { pointerType: 'mouse' });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      const text = screen.queryByRole('tooltip')?.textContent ?? null;
      view.unmount();
      return text;
    } finally {
      vi.useRealTimers();
    }
  };

  it('says the kind and the privacy in the words of its accessible name', async () => {
    tiersEnabled = true;
    expect(await hover({ name: 'Nightly', session_type: 'scheduled' }, 'private')).toBe(
      'Scheduled run, private'
    );
    expect(await hover({ name: 'x', acp: { client: 'Explorer' } }, 'public')).toBe(
      'Chat from another app'
    );
    expect(await hover(PLAIN, 'private')).toBe('Private chat');
  });

  it('opens nothing on an ordinary public chat, or where the row explains it', async () => {
    tiersEnabled = true;
    expect(await hover(PLAIN, 'public')).toBeNull();
    expect(await hover(SUBAGENT, 'private', false)).toBeNull();
  });
});

/**
 * The body ink is decided here, once: muted at rest, default on the active
 * row, and a caller's class still wins because it comes last.
 */
describe('ChatKindIcon body ink', () => {
  it('draws the body muted at rest and in default ink when active', () => {
    tiersEnabled = true;
    const { unmount } = render(<ChatKindIcon session={PLAIN} tier="private" />);
    expect(screen.getByTestId('chat-kind-icon').getAttribute('class')).toContain('text-text-muted');
    unmount();
    render(<ChatKindIcon session={PLAIN} tier="private" isActive />);
    const active = screen.getByTestId('chat-kind-icon').getAttribute('class') ?? '';
    expect(active).toContain('text-text-default');
    expect(active).not.toContain('text-text-muted');
  });

  it("lets the caller's ink win", () => {
    tiersEnabled = true;
    render(<ChatKindIcon session={PLAIN} tier="public" className="text-text-subtle" />);
    const cls = screen.getByTestId('chat-kind-icon').getAttribute('class') ?? '';
    expect(cls).toContain('text-text-subtle');
    expect(cls).not.toContain('text-text-muted');
  });
});

/**
 * The unknown state must LOOK different from Public, not just carry a different
 * attribute. jsdom never loads `main.css` and computes no opacity, so the rule
 * is asserted where it lives — the same reason `styles/composerFocus.test.ts`
 * reads the stylesheet. It is authored CSS keyed on `data-privacy`, never a
 * Tailwind class at the call site: a newly written utility can silently fail to
 * generate under BIOROUTER_NO_HMR, and this state must not depend on that.
 */
describe('the unknown glyph is visibly not the public one', () => {
  const CSS = readFileSync(join(__dirname, '../../styles/main.css'), 'utf8');
  const RULE = /\.br-chat-kind-icon\[data-privacy=['"]unknown['"]\]\s*\{([^}]*)\}/;

  it('is dimmed by an authored rule keyed on the attribute', () => {
    const body = CSS.match(RULE)?.[1];
    expect(body).toBeTruthy();
    const opacity = Number(body!.match(/opacity:\s*([0-9.]+)/)?.[1]);
    expect(opacity).toBeGreaterThan(0);
    expect(opacity).toBeLessThanOrEqual(0.6);
  });

  it('hangs the class the rule selects on every glyph', () => {
    render(<ChatKindIcon session={SUBAGENT} />);
    expect(screen.getByTestId('chat-kind-icon').getAttribute('class') ?? '').toContain(
      'br-chat-kind-icon'
    );
  });

  it('dims nothing that has a known tier', () => {
    expect(CSS).not.toMatch(/\.br-chat-kind-icon\[data-privacy=['"](public|private|off)['"]\]/);
  });
});

/**
 * The lock badge inherits the glyph colour and the glyph always takes the
 * 16px row slot. Both are authored CSS, so they are asserted at the source:
 * jsdom never loads main.css.
 */
describe('the lock badge and the glyph slot are authored', () => {
  const CSS = readFileSync(join(__dirname, '../../styles/main.css'), 'utf8');

  it('inks the lock badge like its glyph', () => {
    const body = CSS.match(/\.br-icon-lock-badge\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(body).toMatch(/color:\s*currentColor/);
  });

  it('sizes every chat glyph to the row icon box', () => {
    const body = CSS.match(/\.br-chat-kind-icon\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(body).toMatch(/width:\s*var\(--icon-row\)/);
    expect(body).toMatch(/height:\s*var\(--icon-row\)/);
  });

  /** The active tab is the strip's active row; `chatKindGlyph.browser.test.tsx`
   * measures the ink, this pins that the rule is authored and not a utility. */
  it("hands an active tab's ink to its glyph", () => {
    const body =
      CSS.match(/\.br-tab\[data-active=['"]true['"]\]\s+\.br-chat-kind-icon\s*\{([^}]*)\}/)?.[1] ??
      '';
    expect(body).toMatch(/color:\s*inherit/);
  });
});
