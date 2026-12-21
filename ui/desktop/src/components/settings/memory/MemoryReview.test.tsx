import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import MemoryReview from './MemoryReview';

const draft = {
  id: 'opaque-version',
  sourceId: 'source-chat',
  fact: 'Use <sample> labels in reports.',
  scope: 'project',
  projectDirectory: '/tmp/example',
  classification: 'restricted',
  institution: 'Example University',
  destination: 'Project Knowledge',
  state: 'pending',
};

afterEach(() => vi.unstubAllGlobals());

describe('MemoryReview', () => {
  it('shows the exact proposal and its audience before acting on the bound version', async () => {
    const list = vi
      .fn()
      .mockResolvedValueOnce({ drafts: [draft] })
      .mockResolvedValue({ drafts: [] });
    const act = vi.fn().mockResolvedValue(204);
    vi.stubGlobal('electron', { listMemoryReview: list, actOnMemoryReview: act });

    render(<MemoryReview />);
    expect(list).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Review suggested memories' }));
    const proposal = await screen.findByText(draft.fact);
    expect(screen.getByText(draft.sourceId)).toBeInTheDocument();
    expect(screen.getByText(draft.destination)).toBeInTheDocument();
    expect(screen.getByText(draft.institution)).toBeInTheDocument();
    expect(act).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Approve' }));
    const dialog = screen.getByRole('dialog');
    expect(within(dialog).getByText(draft.fact)).toBeInTheDocument();
    expect(act).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Approve' }));
    await waitFor(() =>
      expect(act).toHaveBeenCalledExactlyOnceWith('approve', draft.id, draft.scope)
    );
    await waitFor(() => expect(proposal).not.toBeInTheDocument());
  });

  it('loads later pages and offers revoke for an approved memory', async () => {
    const approved = { ...draft, state: 'accepted' };
    const list = vi
      .fn()
      .mockResolvedValueOnce({ drafts: [], nextCursor: 'next' })
      .mockResolvedValueOnce({ drafts: [approved] })
      .mockResolvedValueOnce({ drafts: [] });
    const act = vi.fn().mockResolvedValue(204);
    vi.stubGlobal('electron', { listMemoryReview: list, actOnMemoryReview: act });

    render(<MemoryReview />);
    fireEvent.click(screen.getByRole('button', { name: 'Review suggested memories' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Load more memories' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Revoke' }));
    expect(list).toHaveBeenNthCalledWith(2, 'next');
    expect(screen.queryByRole('button', { name: 'Approve' })).not.toBeInTheDocument();
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Revoke' }));
    await waitFor(() =>
      expect(act).toHaveBeenCalledExactlyOnceWith('revoke', draft.id, draft.scope)
    );
    await waitFor(() => expect(screen.queryByText(draft.fact)).not.toBeInTheDocument());
  });

  it('allows revocation when the source details are unavailable', async () => {
    const redacted = {
      id: draft.id,
      scope: draft.scope,
      destination: draft.destination,
      state: 'accepted',
    };
    const list = vi
      .fn()
      .mockResolvedValueOnce({ drafts: [redacted] })
      .mockResolvedValue({ drafts: [] });
    const act = vi.fn().mockResolvedValue(204);
    vi.stubGlobal('electron', { listMemoryReview: list, actOnMemoryReview: act });

    render(<MemoryReview />);
    fireEvent.click(screen.getByRole('button', { name: 'Review suggested memories' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Revoke' }));
    const dialog = screen.getByRole('dialog');
    expect(within(dialog).getByText('Source details are unavailable.')).toBeInTheDocument();
    expect(within(dialog).queryByText('Source chat')).not.toBeInTheDocument();
    expect(within(dialog).queryByText('Privacy classification')).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Revoke' }));
    await waitFor(() =>
      expect(act).toHaveBeenCalledExactlyOnceWith('revoke', draft.id, draft.scope)
    );
  });

  it('clears a stale proposal and requires another review', async () => {
    const list = vi
      .fn()
      .mockResolvedValueOnce({ drafts: [draft] })
      .mockResolvedValue({ drafts: [] });
    const act = vi.fn().mockResolvedValue(409);
    vi.stubGlobal('electron', { listMemoryReview: list, actOnMemoryReview: act });

    render(<MemoryReview />);
    fireEvent.click(screen.getByRole('button', { name: 'Review suggested memories' }));
    await screen.findByText(draft.fact);
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Dismiss' }));
    await screen.findByText('This memory changed. Review the current list before trying again.');
    expect(screen.queryByText(draft.fact)).not.toBeInTheDocument();
    expect(list).toHaveBeenCalledTimes(2);
  });
});
