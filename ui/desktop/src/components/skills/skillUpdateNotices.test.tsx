import { act, render, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CatalogDelta, SkillNotice } from '../../api';
import { CATALOG_CHANGED_EVENT } from '../../utils/catalogSubscription';
import { SKILL_UPDATES_COPY } from './copy';
import {
  deltaHasSkillNotice,
  openSkillsPage,
  showSkillNotices,
  useSkillUpdateNotices,
} from './skillUpdateNotices';

/**
 * Notices about BAAM skill updates are said once per surface: the renderer claims them from the
 * daemon with the person's proof and shows only what comes back. An automatic update that went
 * through says nothing (docs/extensions/skill-updates.md).
 */

const mocks = vi.hoisted(() => ({
  claimSkillUpdateNotices: vi.fn(),
  toastWarning: vi.fn(),
  toastError: vi.fn(),
  browser: false,
}));

vi.mock('../../api', () => ({
  claimSkillUpdateNotices: (...a: unknown[]) => mocks.claimSkillUpdateNotices(...a),
}));
vi.mock('../../toasts', () => ({
  toastWarning: mocks.toastWarning,
  toastError: mocks.toastError,
}));
vi.mock('../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof-of-person' }),
}));
vi.mock('../../utils/surface', () => ({
  isBrowserSurface: () => mocks.browser,
}));

function notice(kind: 'changed' | 'failed', installId: string): SkillNotice {
  return {
    key: `${kind}:${installId}:sha256-fixture`,
    installId,
    kind,
    text: `${installId} ${kind}.`,
    createdAt: '2026-12-05T00:00:00Z',
    shown: { desktop: false, served: false, terminal: false },
  } as SkillNotice;
}

function delta(change: string): CatalogDelta {
  return {
    revision: 2,
    changes: [{ reason: 'update', skills: [{ id: 'r-scripting', change }] }],
  } as unknown as CatalogDelta;
}

function Probe() {
  useSkillUpdateNotices();
  return null;
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.browser = false;
  window.location.hash = '';
});

describe('deltaHasSkillNotice', () => {
  it('answers only for a waiting or failed update', () => {
    expect(deltaHasSkillNotice(delta('updateAvailable'))).toBe(true);
    expect(deltaHasSkillNotice(delta('updateFailed'))).toBe(true);
    // Negative controls: an update that went through, and no delta at all.
    expect(deltaHasSkillNotice(delta('updated'))).toBe(false);
    expect(deltaHasSkillNotice(delta('added'))).toBe(false);
    expect(deltaHasSkillNotice(undefined)).toBe(false);
  });
});

describe('showSkillNotices', () => {
  it('says skills held for the person once, with Review opening the Skills page', () => {
    showSkillNotices([notice('changed', 'r-scripting'), notice('changed', 'single-cell')]);
    expect(mocks.toastWarning).toHaveBeenCalledTimes(1);
    const shown = mocks.toastWarning.mock.calls[0][0];
    expect(shown.title).toBe(SKILL_UPDATES_COPY.noticeChangedTitle(2));
    expect(shown.msg).toBe('r-scripting changed. single-cell changed.');
    expect(shown.action.label).toBe(SKILL_UPDATES_COPY.noticeReview);
    shown.action.onClick();
    expect(window.location.hash).toBe('#/skills');
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it('says failures as an error that can be debugged with Biorouter', () => {
    showSkillNotices([notice('failed', 'r-scripting')]);
    expect(mocks.toastWarning).not.toHaveBeenCalled();
    expect(mocks.toastError).toHaveBeenCalledWith({
      title: SKILL_UPDATES_COPY.noticeFailedTitle(1),
      msg: 'r-scripting failed.',
      debugFailure: {
        kind: 'skill',
        name: 'r-scripting',
        command: 'biorouter skill update r-scripting',
      },
    });
  });

  it('says nothing for nothing', () => {
    showSkillNotices([]);
    expect(mocks.toastWarning).not.toHaveBeenCalled();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });
});

describe('useSkillUpdateNotices', () => {
  it('claims on mount with the proof, for this surface, and shows what came back', async () => {
    mocks.claimSkillUpdateNotices.mockResolvedValue({ data: [notice('changed', 'r-scripting')] });
    render(<Probe />);
    await waitFor(() => expect(mocks.toastWarning).toHaveBeenCalledTimes(1));
    expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledWith({
      body: { surface: 'desktop' },
      headers: { 'X-User-Action': 'proof-of-person' },
      throwOnError: true,
    });
  });

  it('claims for the served page in a browser, naming no provider', async () => {
    // A served page's person is its cookie and Fetch Metadata; the provider `userActionHeaders`
    // names in a browser marks a model, which the daemon refuses here.
    mocks.browser = true;
    mocks.claimSkillUpdateNotices.mockResolvedValue({ data: [] });
    render(<Probe />);
    await waitFor(() =>
      expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledWith({
        body: { surface: 'served' },
        headers: {},
        throwOnError: true,
      })
    );
  });

  it('claims again when a run makes a notice, and not for other catalog changes', async () => {
    mocks.claimSkillUpdateNotices.mockResolvedValue({ data: [] });
    render(<Probe />);
    await waitFor(() => expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledTimes(1));

    act(() => {
      window.dispatchEvent(new CustomEvent(CATALOG_CHANGED_EVENT, { detail: delta('updated') }));
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledTimes(1);

    mocks.claimSkillUpdateNotices.mockResolvedValue({ data: [notice('failed', 'r-scripting')] });
    act(() => {
      window.dispatchEvent(
        new CustomEvent(CATALOG_CHANGED_EVENT, { detail: delta('updateFailed') })
      );
    });
    await waitFor(() => expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(mocks.toastError).toHaveBeenCalledTimes(1));
  });

  it('shows nothing when the claim is refused', async () => {
    mocks.claimSkillUpdateNotices.mockRejectedValue(new Error('needs the person'));
    render(<Probe />);
    await waitFor(() => expect(mocks.claimSkillUpdateNotices).toHaveBeenCalledTimes(1));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(mocks.toastWarning).not.toHaveBeenCalled();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });
});

describe('openSkillsPage', () => {
  it('navigates the hash router to the Skills page', () => {
    openSkillsPage();
    expect(window.location.hash).toBe('#/skills');
  });
});
