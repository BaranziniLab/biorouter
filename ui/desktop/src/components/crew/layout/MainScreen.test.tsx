import { act, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CrewScreen } from '../state/crewStatus';
import { makeController, renderWithController } from '../timeline/timelineTestUtils';
import { MainScreen } from './MainScreen';

afterEach(() => {
  vi.useRealTimers();
});

const body = () => document.querySelector<HTMLElement>('.crew-frame-screen-body') as HTMLElement;
const bones = () => document.querySelectorAll('.crew-frame-bone-message').length;

function renderScreen(screenName: CrewScreen) {
  const connection = {
    id: 'conn-1',
    name: 'Fixture',
    ssh_target: 'alice@hpc.example.edu',
    status: 'connected',
  } as never;
  const controller = makeController({
    screen: screenName,
    snapshot: null,
    channel: null,
    connection,
    connections: [connection],
  });
  const view = renderWithController(<MainScreen withBand />, controller);
  return {
    ...view,
    moveTo(next: CrewScreen) {
      view.rerenderWith({ ...controller, screen: next });
    },
  };
}

describe('the main area while Crew connects or checks (Q2-59)', () => {
  it.each<CrewScreen>(['loading', 'checking'])(
    '%s names the wait immediately and stays still',
    (screenName) => {
      vi.useFakeTimers();
      renderScreen(screenName);
      expect(within(body()).getByRole('status')).not.toBeEmptyDOMElement();
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(bones()).toBe(0);
      expect(within(body()).getByRole('status')).toBeVisible();
      expect(body().textContent?.trim()).not.toBe('');
    }
  );

  it('connecting shows its setup card at once', () => {
    renderScreen('connecting');
    expect(screen.getByTestId('crew-connecting')).toBeVisible();
    expect(body().textContent?.trim()).not.toBe('');
  });

  it('never blanks again when connecting hands over to checking', () => {
    vi.useFakeTimers();
    const view = renderScreen('connecting');
    act(() => {
      vi.advanceTimersByTime(2000);
    });
    view.moveTo('checking');
    expect(bones()).toBe(0);
    expect(within(body()).getByRole('status')).toBeVisible();
  });

  it('shows a new status immediately on a second wait', () => {
    vi.useFakeTimers();
    const view = renderScreen('checking');
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(bones()).toBe(0);
    expect(within(body()).getByRole('status')).toBeVisible();
    view.moveTo('offline');
    view.moveTo('checking');
    expect(bones()).toBe(0);
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(bones()).toBe(0);
    expect(within(body()).getByRole('status')).toBeVisible();
  });
});
