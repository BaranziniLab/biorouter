import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { atKeyboard } from '../../test/keyboard';
import { SidebarProvider } from '../ui/sidebar';
import {
  getSessionTitlePadding,
  getTitlebarControlInset,
  getTitlebarControlReserve,
  TitlebarControls,
  TITLEBAR_CONTROL_RESERVE_PROPERTY,
} from './TitlebarControls';

let restore = () => {};

beforeEach(() => {
  vi.stubGlobal('innerWidth', 800);
  vi.stubGlobal('matchMedia', (media: string) => ({
    matches: false,
    media,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
});
afterEach(() => {
  vi.unstubAllGlobals();
  restore();
  restore = () => {};
});

describe('TitlebarControls', () => {
  it('keeps the floor disclosure clickable, named, and clear of the window buttons', () => {
    restore = atKeyboard('mac');
    render(
      <SidebarProvider defaultOpen={false}>
        <TitlebarControls hidden={false} isMacOS />
      </SidebarProvider>
    );
    const controls = screen.getByTestId('titlebar-controls');
    expect(controls).toHaveClass('no-drag', 'pointer-events-auto', 'z-[190]', 'isolate');
    expect(controls).toHaveStyle({ left: '76px', top: '8px' });
    expect(screen.getAllByRole('button')).toHaveLength(1);
    expect(screen.queryByTestId('titlebar-new-window')).not.toBeInTheDocument();
    const toggle = screen.getByRole('button', { name: 'Conversations' });
    expect(toggle).toHaveAttribute('aria-keyshortcuts', 'Meta+B');
    expect(toggle).toHaveAttribute('aria-controls', 'conversations-column');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    expect(toggle).toHaveStyle({ width: '28px', height: '28px' });
    expect(toggle.title).toBe('Show conversations · ⌘B');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    expect(toggle.title).toBe('Hide conversations · ⌘B');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
  });

  it('reserves the floor toggle plus a gap and leaves setup on its own inset', () => {
    expect(getTitlebarControlReserve(true)).toBe(112);
    expect(getTitlebarControlReserve(false)).toBe(52);
    expect(getTitlebarControlInset(true)).toBe(100);
    expect(getTitlebarControlInset(false)).toBe(16);
    expect(TITLEBAR_CONTROL_RESERVE_PROPERTY).toBe('--biorouter-titlebar-control-reserve');
    expect(getSessionTitlePadding(true)).toBe('var(--biorouter-titlebar-control-reserve, 112px)');
    expect(getSessionTitlePadding(false)).toBe('16px');
  });

  it('opens the served drawer, with the key of the computer the browser is on', () => {
    restore = atKeyboard('windows', 'served');
    render(
      <SidebarProvider defaultOpen>
        <TitlebarControls hidden={false} isMacOS={false} />
      </SidebarProvider>
    );
    const toggle = screen.getByRole('button', { name: 'Conversations' });
    expect(screen.getByTestId('titlebar-controls')).toHaveStyle({ left: '16px', top: '8px' });
    expect(toggle).toHaveAttribute('aria-keyshortcuts', 'Control+B');
    expect(toggle.title).toBe('Show conversations · Ctrl+B');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(toggle.title).toBe('Hide conversations · Ctrl+B');
  });

  it('returns the toggle to the rail at exactly 815px', () => {
    vi.stubGlobal('innerWidth', 815);
    render(
      <SidebarProvider>
        <TitlebarControls hidden={false} isMacOS />
      </SidebarProvider>
    );
    expect(screen.queryByTestId('titlebar-controls')).not.toBeInTheDocument();
  });

  it('does not leave an invisible click layer over an open mobile sidebar', () => {
    render(
      <SidebarProvider>
        <TitlebarControls hidden isMacOS />
      </SidebarProvider>
    );
    expect(screen.queryByTestId('titlebar-controls')).not.toBeInTheDocument();
  });
});
