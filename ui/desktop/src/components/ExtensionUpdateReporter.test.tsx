import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render } from '@testing-library/react';
import type { ExtensionUpdateEvent } from '../utils/extensionUpdater';

const toastError = vi.fn();
const toastWarning = vi.fn();
const success = vi.fn();
vi.mock('../toasts', () => ({
  toastError: (...a: unknown[]) => toastError(...a),
  toastWarning: (...a: unknown[]) => toastWarning(...a),
  toastService: { success: (...a: unknown[]) => success(...a) },
}));
// The BAAM skill notices are their own source over HTTP, pinned in
// skills/skillUpdateNotices.test.tsx; these tests cover the extension channel.
vi.mock('./skills/skillUpdateNotices', () => ({ useSkillUpdateNotices: () => {} }));

const acceptUnpinned = vi.fn();

import ExtensionUpdateReporter from './ExtensionUpdateReporter';

let emit: (e: ExtensionUpdateEvent) => void = () => {};

beforeEach(() => {
  toastError.mockReset();
  toastWarning.mockReset();
  success.mockReset();
  acceptUnpinned.mockReset().mockResolvedValue({ ok: true });
  // @ts-expect-error — partial stub, only what the reporter touches.
  window.electron = {
    acceptUnpinnedExtensionUpdate: (...a: unknown[]) => acceptUnpinned(...a),
    onExtensionUpdateEvent: (cb: (e: ExtensionUpdateEvent) => void) => {
      emit = cb;
      // Matches the bridge's disposer shape, and it really is called: the
      // shared setup installs an `afterEach(cleanup)` (src/test/setup.ts), so
      // React unmounts the reporter after every test here. Clearing `emit` on
      // dispose keeps a stale callback from a previous test out of the next
      // one. Counting listeners across mounts is the other file's job,
      // ExtensionUpdateReporter.listeners.test.tsx.
      return () => {
        emit = () => {};
      };
    },
  };
});

describe('ExtensionUpdateReporter', () => {
  it('reports a failed update that used to be silent', () => {
    render(<ExtensionUpdateReporter />);
    emit({
      type: 'update-error',
      ext: 'spokeagent',
      displayName: 'SPOKE Agent',
      error: 'uv sync failed',
    });

    expect(toastError).toHaveBeenCalledTimes(1);
    const arg = toastError.mock.calls[0][0];
    expect(arg.title).toContain('SPOKE Agent');
    expect(arg.msg).toContain('uv sync failed');
  });

  it('offers the debug session on a failure', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-error', ext: 'spokeagent', displayName: 'SPOKE Agent', error: 'boom' });

    const arg = toastError.mock.calls[0][0];
    expect(arg.debugFailure).toMatchObject({ kind: 'extension', name: 'spokeagent' });
  });

  it('names the extension even when only the id is known', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-error', ext: 'cdwagent', error: 'boom' });
    expect(toastError.mock.calls[0][0].title).toContain('cdwagent');
  });

  it('stays quiet when nothing was updated', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'all-done', updatedCount: 0 });
    expect(success).not.toHaveBeenCalled();
  });

  it('reports a successful update once, with correct plurality', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'all-done', updatedCount: 1 });
    expect(success).toHaveBeenCalledTimes(1);
    expect(success.mock.calls[0][0].msg).toContain('1 extension updated');

    emit({ type: 'all-done', updatedCount: 3 });
    expect(success.mock.calls[1][0].msg).toContain('3 extensions updated');
  });

  /**
   * OP-P0-11. An update whose new bundle shipped no `uv.lock` had its packages
   * resolved during the update. That is said in the one update notice, never
   * left to the daemon log.
   */
  it('names an updated extension whose packages were resolved during the update', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'all-done', updatedCount: 2, unpinned: ['BiorOffice'] });

    expect(success).toHaveBeenCalledTimes(1);
    const { msg } = success.mock.calls[0][0];
    expect(msg).toContain('2 extensions updated');
    expect(msg).toContain('BiorOffice had no lock file');
    expect(msg).toContain('resolved during the update');
  });

  it('names every such extension once', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'all-done', updatedCount: 3, unpinned: ['BiorOffice', 'SPOKE'] });

    const { msg } = success.mock.calls[0][0];
    expect(msg).toContain('BiorOffice and SPOKE had no lock files');
    expect(msg).toContain('their packages were resolved during the update');
  });

  it('adds nothing when every updated bundle shipped its lock file', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'all-done', updatedCount: 1 });

    expect(success.mock.calls[0][0].msg).toBe('1 extension updated to the latest version.');
  });

  /**
   * OP-P0-11, review round 2. The background updater held a release that would
   * resolve the packages of an install its author pinned. The notice says why,
   * stays until it is answered, and its one action is the person's acceptance.
   */
  it('asks before an update that would resolve the packages of a pinned install', async () => {
    render(<ExtensionUpdateReporter />);
    emit({
      type: 'update-held',
      ext: 'biorofficeagent',
      displayName: 'BiorOffice',
      from: '1.1.0',
      to: '1.2.0',
      heldId: 'held-1',
    });

    expect(toastError).not.toHaveBeenCalled();
    expect(toastWarning).toHaveBeenCalledTimes(1);
    const arg = toastWarning.mock.calls[0][0];
    expect(arg.title).toContain('BiorOffice 1.2.0');
    expect(arg.msg).toContain('no lock file');
    expect(arg.msg).toContain('resolve its packages');
    expect(arg.action.label).toBe('Update anyway');
    expect(acceptUnpinned).not.toHaveBeenCalled();

    await arg.action.onClick();
    expect(acceptUnpinned).toHaveBeenCalledWith('held-1');
    expect(toastError).not.toHaveBeenCalled();
  });

  it('shows the updater error once when accepting a held release fails', async () => {
    acceptUnpinned.mockImplementation(async () => {
      emit({ type: 'update-error', ext: 'x', error: 'Setup failed' });
      return { error: 'Setup failed', reported: true };
    });
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-held', ext: 'x', to: '2.0.0', heldId: 'review' });
    await toastWarning.mock.calls[0][0].action.onClick();
    expect(toastError).toHaveBeenCalledTimes(1);
    expect(toastError.mock.calls[0][0]).toMatchObject({
      msg: 'Setup failed',
      debugFailure: { kind: 'extension' },
    });
    expect(success).not.toHaveBeenCalled();
  });

  it('reports an acceptance that could not be sent', async () => {
    acceptUnpinned.mockResolvedValue({ error: 'This update is no longer waiting.' });
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-held', ext: 'x', displayName: 'X', to: '2.0.0', heldId: 'held-2' });

    await toastWarning.mock.calls[0][0].action.onClick();

    expect(toastError).toHaveBeenCalledTimes(1);
    expect(toastError.mock.calls[0][0].title).toContain('X');
    expect(toastError.mock.calls[0][0].msg).toContain('no longer waiting');
  });

  it('says nothing when the app quit before an acceptance was applied', async () => {
    acceptUnpinned.mockResolvedValue({ stopped: true });
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-held', ext: 'x', displayName: 'X', to: '2.0.0', heldId: 'held-3' });

    await toastWarning.mock.calls[0][0].action.onClick();

    expect(acceptUnpinned).toHaveBeenCalledWith('held-3');
    expect(toastError).not.toHaveBeenCalled();
    expect(success).not.toHaveBeenCalled();
  });

  it('ignores the progress chatter', () => {
    render(<ExtensionUpdateReporter />);
    emit({ type: 'update-found', ext: 'x' });
    emit({ type: 'update-start', ext: 'x' });
    emit({ type: 'update-progress', ext: 'x', percent: 50 });
    emit({ type: 'update-done', ext: 'x' });
    expect(toastError).not.toHaveBeenCalled();
    expect(success).not.toHaveBeenCalled();
  });
});
