import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { flushSync } from 'react-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';
import { ShellRail, type RailItem } from './ShellRail';

const toggle = vi.hoisted(() => vi.fn());
vi.mock('../ui/sidebar', () => ({
  useSidebar: () => ({ isMobile: false, open: true, openMobile: false, toggleSidebar: toggle }),
}));
vi.mock('./EnvironmentBadge', () => ({ default: () => null }));

function item(label: string, active = false): RailItem {
  return {
    path: '/' + label.toLowerCase(),
    label,
    icon: () => <svg aria-hidden />,
    active,
    unread: 0,
    accessibleLabel: label,
    testId: 'rail-' + label,
    onSelect: vi.fn(),
  };
}
function show() {
  const home = item('Home');
  const crew = { ...item('Crew'), unread: 4, accessibleLabel: 'Crew, 4 unread' };
  const workflows = item('Workflows');
  const skills = item('Skills', true);
  const settings = item('Settings');
  render(<ShellRail primary={[home, crew]} components={[workflows, skills]} settings={settings} />);
  return { home, crew, workflows, skills, settings };
}
function resize(height: number) {
  vi.stubGlobal('innerHeight', height);
  fireEvent(window, new Event('resize'));
}
beforeEach(() => resize(800));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe('Main navigation', () => {
  it.each([
    ['darwin', false, true],
    ['win32', false, false],
    ['linux', false, false],
    ['darwin', true, false],
  ])('on %s (served: %s) leaves room for window buttons: %s', (platform, served, room) => {
    vi.stubGlobal('electron', { ...window.electron, platform });
    if (served) document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    try {
      show();
      expect(screen.getByRole('navigation').hasAttribute('data-window-buttons')).toBe(room);
    } finally {
      delete document.documentElement.dataset.biorouterSurface;
    }
  });

  it('keeps a single active route, the real count, and the same toggle', async () => {
    const user = userEvent.setup();
    const { crew } = show();
    expect(screen.getByRole('img', { name: 'Biorouter' })).toBeInTheDocument();
    expect(screen.getByRole('button', { current: 'page' })).toHaveAccessibleName('Skills');
    const channel = screen.getByRole('button', { name: 'Crew, 4 unread' });
    expect(channel).toHaveTextContent('4');
    await user.click(channel);
    expect(crew.onSelect).toHaveBeenCalledOnce();
    const button = screen.getByRole('button', { name: 'Conversations', pressed: true });
    expect(button).toHaveAttribute('aria-controls', 'conversations-column');
    await user.click(button);
    expect(toggle).toHaveBeenCalledOnce();
  });
  it('still folds when a width watcher commits a render earlier in the same resize', () => {
    const element = () => (
      <ShellRail
        primary={[item('Home')]}
        components={[item('Models', true)]}
        settings={item('Settings')}
      />
    );
    // Chromium can commit a sidebar-width change before it delivers this
    // same resize event to the rail. A new listener misses that dispatch.
    const updateWidth = () => flushSync(() => view.rerender(element()));
    window.addEventListener('resize', updateWidth);
    const view = render(element());
    try {
      screen.getByRole('button', { name: 'Models' }).focus();
      resize(700);
      expect(screen.getByRole('button', { name: 'Components, Models' })).toHaveFocus();
      resize(706);
      expect(screen.getByRole('button', { name: 'Models' })).toHaveFocus();
      resize(800);
      expect(screen.getByRole('navigation')).toHaveAttribute('data-mode', 'normal');
    } finally {
      window.removeEventListener('resize', updateWidth);
    }
  });

  it('preserves keyboard context on both sides of the folded height', async () => {
    const user = userEvent.setup();
    show();
    await user.tab();
    expect(screen.getByRole('button', { name: 'Home' })).toHaveFocus();
    await user.keyboard('{ArrowUp}{ArrowDown}{ArrowDown}{ArrowDown}');
    expect(screen.getByRole('button', { name: 'Skills' })).toHaveFocus();
    resize(705);
    expect(screen.getByRole('button', { name: /Components, Skills/ })).toHaveFocus();
    resize(706);
    expect(screen.getByRole('button', { name: 'Skills' })).toHaveFocus();
  });
  it('uses the same actions from the short-window keyboard menu', async () => {
    const user = userEvent.setup();
    resize(700);
    const { workflows } = show();
    const button = screen.getByRole('button', { name: /Components/ });
    button.focus();
    await user.keyboard('{Enter}');
    const first = await screen.findByRole('menuitem', { name: 'Workflows' });
    expect(first).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(workflows.onSelect).toHaveBeenCalledOnce();
    expect(screen.queryByRole('menu')).toBeNull();
  });
  it('waits once for the pointer, glides over a gap and cancels on Escape or unmount', () => {
    vi.useFakeTimers();
    show();
    const tip = document.querySelector('.shell-tip')!;
    const home = screen.getByRole('button', { name: 'Home' });
    const crew = screen.getByRole('button', { name: /Crew/ });
    fireEvent.pointerOver(home, { pointerType: 'mouse' });
    act(() => vi.advanceTimersByTime(249));
    expect(tip).not.toHaveAttribute('data-open');
    act(() => vi.advanceTimersByTime(1));
    expect(tip).toHaveAttribute('data-open');
    expect(tip.querySelector('[data-on]')).toHaveTextContent('Home');
    fireEvent.pointerOut(home);
    act(() => vi.advanceTimersByTime(80));
    fireEvent.pointerOver(crew, { pointerType: 'mouse' });
    expect(tip.querySelector('[data-on]')).toHaveTextContent('Crew');
    fireEvent.keyDown(crew, { key: 'Escape' });
    expect(tip).not.toHaveAttribute('data-open');
    fireEvent.pointerOver(home, { pointerType: 'mouse' });
    cleanup();
    act(() => vi.advanceTimersByTime(1000));
    expect(tip.isConnected).toBe(false);
  });
});
