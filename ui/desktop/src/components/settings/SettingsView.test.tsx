import { act, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import SettingsView from './SettingsView';
import { SETTINGS_SECTION_IDS } from './settingsSections';
import { settingsShellCopy } from './app/copy';
import { recall } from './lastKnown';

vi.mock('./app/AppSettingsSection', async () => {
  const { default: PrivacyPanel } = await import('./privacy/PrivacyPanel');
  return {
    default: ({ sectionId }: { sectionId?: string }) => (
      <div data-testid="section-app" data-target={sectionId}>
        <section id={SETTINGS_SECTION_IDS.appearance} />
        <section id={SETTINGS_SECTION_IDS.approvals} data-testid="section-approvals">
          <h2>Approvals</h2>
          <div className="biorouter-settings-row" data-testid="row-approval-mode" />
        </section>
        <section id={SETTINGS_SECTION_IDS.display} data-testid="section-display" />
        <PrivacyPanel />
      </div>
    ),
  };
});

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    read: vi.fn(async () => undefined),
    upsert: vi.fn(async () => undefined),
  }),
}));

const disclosureAsks = vi.hoisted(() => ({ count: 0 }));
vi.mock('../privacy/disclosureCopy', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../privacy/disclosureCopy')>();
  return {
    ...actual,
    readDisclosureAcknowledgement: () => {
      disclosureAsks.count += 1;
      return actual.readDisclosureAcknowledgement();
    },
  };
});

// The Usage row's read is asked for when Settings opens too (V4-R7-3). It goes through the API
// client, which this file does not stub, so the warm-up is a spy: this file asserts that Settings
// asks, `warmSettings.test.ts` and `loadUsage.test.tsx` cover what happens next.
const usageWarmups = vi.hoisted(() => ({ count: 0 }));
vi.mock('./usage/loadUsage', () => ({
  warmUsageSnapshot: () => {
    usageWarmups.count += 1;
  },
}));

const renderSettings = (viewOptions = {}) =>
  render(<SettingsView onClose={() => {}} setView={() => {}} viewOptions={viewOptions} />);

const scrollIntoView = vi.fn();

beforeEach(() => {
  scrollIntoView.mockReset();
  Element.prototype.scrollIntoView = scrollIntoView;
});

afterEach(() => {
  vi.useRealTimers();
});

describe('SettingsView', () => {
  it('preloads the privacy statement and current usage on open', async () => {
    disclosureAsks.count = 0;
    usageWarmups.count = 0;
    renderSettings();
    await act(async () => {});
    expect(disclosureAsks.count).toBeGreaterThanOrEqual(1);
    expect(usageWarmups.count).toBe(1);
  });

  it('asks for Chat and App values on open', async () => {
    renderSettings();
    await act(async () => {});
    expect(recall('approvalMode')).toBe('auto');
    expect(recall('maxTurns')).toBeNull();
    expect(recall('announceOnly')).toBe(false);
    expect(recall('openSubagentTabs')).toBe(false);
  });

  it('puts privacy on the same page as the appearance and approval controls', async () => {
    renderSettings();
    const page = screen.getByTestId('section-app');
    expect(await within(page).findByRole('switch', { name: /Privacy tiers/ })).toBeInTheDocument();
    expect(page.querySelector('#' + SETTINGS_SECTION_IDS.appearance)).toBeInTheDocument();
    expect(within(page).getByRole('heading', { name: 'Approvals' })).toBeInTheDocument();
  });

  it('still honours an old deep link to the privacy section', async () => {
    renderSettings({ section: 'privacy' });
    expect(screen.getByTestId('section-app')).toHaveAttribute(
      'data-target',
      SETTINGS_SECTION_IDS.privacy
    );
    expect(await screen.findByRole('switch', { name: /Privacy tiers/ })).toBeInTheDocument();
  });

  it('holds just the title in the page header', () => {
    renderSettings();
    const band = screen.getByTestId('page-header');
    expect(within(band).getByRole('heading', { level: 1 })).toHaveTextContent(
      settingsShellCopy.title
    );
    expect(band.textContent).toBe(settingsShellCopy.title);
    expect(screen.queryByRole('tablist')).toBeNull();
    expect(screen.queryByRole('tabpanel')).toBeNull();
  });
});

describe('Settings scrolling', () => {
  const viewport = () =>
    document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]') as HTMLElement;

  it('starts at the top with no deep link', () => {
    renderSettings();
    expect(viewport().scrollTop).toBe(0);
    expect(scrollIntoView).not.toHaveBeenCalled();
  });

  it('scrolls a deep-linked section into view and washes its first row', async () => {
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout'] });
    renderSettings({ section: 'modes' });
    const section = screen.getByTestId('section-approvals');
    const row = screen.getByTestId('row-approval-mode');
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    expect(scrollIntoView).toHaveBeenCalledWith(expect.objectContaining({ block: 'start' }));
    expect(scrollIntoView.mock.contexts[0]).toBe(section);
    // The control the link names, not the whole section around it.
    expect(row).toHaveClass('br-highlight');
    expect(section).not.toHaveClass('br-highlight');
    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    expect(row).not.toHaveClass('br-highlight');
  });

  it('washes the Privacy switch, which the link names, and not the model row above it', async () => {
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout'] });
    renderSettings({ section: 'privacy' });
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    const panel = document.querySelector('[data-privacy-panel]')!;
    expect(scrollIntoView.mock.contexts[0]).toBe(panel);
    expect(panel.querySelector('[data-setting-id="privacy.tiers"]')).toHaveClass('br-highlight');
    expect(panel.querySelectorAll('.br-highlight')).toHaveLength(1);
  });

  it('washes the whole section when it holds no row, and ends the wash with its animation', async () => {
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout'] });
    renderSettings({ section: 'styles' });
    const section = screen.getByTestId('section-display');
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    expect(section).toHaveClass('br-highlight');

    // A child's animation bubbles up and must not end the wash early...
    const child = document.createElement('span');
    section.appendChild(child);
    act(() => {
      child.dispatchEvent(new Event('animationend', { bubbles: true }));
    });
    expect(section).toHaveClass('br-highlight');

    // ...the section's own does.
    act(() => {
      section.dispatchEvent(new Event('animationend'));
    });
    expect(section).not.toHaveClass('br-highlight');
  });

  it('follows a new deep link on the open page', async () => {
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout'] });
    const { rerender } = renderSettings();
    viewport().scrollTop = 600;
    rerender(
      <SettingsView onClose={() => {}} setView={() => {}} viewOptions={{ section: 'app' }} />
    );
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    expect(scrollIntoView.mock.contexts[0]).toBe(
      document.getElementById(SETTINGS_SECTION_IDS.appearance)
    );
  });

  it('keeps the section in view while the sections above it load, until the person scrolls (S5-6)', async () => {
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout'] });
    let height = 1000;
    renderSettings({ section: 'modes' });
    Object.defineProperty(viewport(), 'scrollHeight', { configurable: true, get: () => height });
    const section = screen.getByTestId('section-approvals');
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(1);

    // A section above finishes loading and the page grows: the target is scrolled to again, at once.
    height = 1400;
    await act(async () => {
      vi.advanceTimersByTime(50);
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(2);
    expect(scrollIntoView.mock.contexts[1]).toBe(section);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ behavior: 'auto', block: 'start' });

    // The person scrolls: the page is theirs again, however it grows.
    act(() => {
      window.dispatchEvent(new Event('wheel'));
    });
    height = 1800;
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(2);
  });

  it('stops keeping the section in view after a moment', async () => {
    vi.useFakeTimers({
      toFake: ['requestAnimationFrame', 'setTimeout', 'clearTimeout', 'performance'],
    });
    let height = 1000;
    renderSettings({ section: 'modes' });
    Object.defineProperty(viewport(), 'scrollHeight', { configurable: true, get: () => height });
    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    const calls = scrollIntoView.mock.calls.length;
    height = 1400;
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(scrollIntoView).toHaveBeenCalledTimes(calls);
  });

  it('jumps instead of gliding when the person prefers reduced motion', async () => {
    const matchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches: query.includes('reduce'),
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      onchange: null,
      dispatchEvent: () => false,
    })) as typeof window.matchMedia;
    try {
      vi.useFakeTimers({ toFake: ['requestAnimationFrame'] });
      renderSettings({ section: 'modes' });
      await act(async () => {
        vi.advanceTimersByTime(50);
      });
      expect(scrollIntoView).toHaveBeenCalledWith(expect.objectContaining({ behavior: 'auto' }));
    } finally {
      window.matchMedia = matchMedia;
    }
  });
});

/**
 * Settings reads the CHAT measure (760px), not the fluid page measure
 * (operator decision, 2026-09-07): it is a column of labelled rows, so width
 * beyond the measure separates each control from the label it names instead of
 * showing more.
 *
 * ⚠ **What this can and cannot see.** jsdom has no layout engine and never runs
 * Tailwind, so the WIDTH is unassertable here; what is assertable is the
 * attribute that selects it. The band is not a reading column (it runs edge to
 * edge), so the body is the one column, and it is pinned so that a second
 * column added on the default size fails here rather than shipping a step in
 * the left edge. `styles/measures.test.ts` closes the remaining case this file
 * cannot see: a `<ReadableContent` written with no `size` prop at all.
 */
describe('SettingsView sits on the chat measure', () => {
  const readableColumns = () =>
    [...document.querySelectorAll('.biorouter-readable-content')] as HTMLElement[];

  it('renders one reading column, on the chat size', () => {
    renderSettings();

    const columns = readableColumns();
    expect(columns).toHaveLength(1);
    for (const column of columns) expect(column.dataset.size).toBe('chat');
  });

  it('keeps the column on the chat size after following a link to privacy', async () => {
    const { rerender } = renderSettings();
    rerender(
      <SettingsView onClose={() => {}} setView={() => {}} viewOptions={{ section: 'privacy' }} />
    );
    await screen.findByRole('switch', { name: /Privacy tiers/ });

    const columns = readableColumns();
    expect(columns).toHaveLength(1);
    for (const column of columns) expect(column.dataset.size).toBe('chat');
  });

  /**
   * W2-PRV-11. Radix dismisses its dialogs on a capture-phase Escape and marks
   * the event handled with preventDefault(); the Settings listener used to
   * leave Settings on that same key press, so closing a modal also went Home.
   */
  it('leaves Settings on a bare Escape, but not on one a dialog already handled', () => {
    const onClose = vi.fn();
    render(<SettingsView onClose={onClose} setView={() => {}} viewOptions={{}} />);

    const handledByDialog = (event: KeyboardEvent) => event.preventDefault();
    document.addEventListener('keydown', handledByDialog, { capture: true });
    document.body.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
    );
    document.removeEventListener('keydown', handledByDialog, { capture: true });
    expect(onClose).not.toHaveBeenCalled();

    document.body.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
    );
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
