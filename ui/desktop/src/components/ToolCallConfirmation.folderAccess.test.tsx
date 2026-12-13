import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import ToolConfirmation from './ToolCallConfirmation';
import { noteCardEnded, resetStreamedCrewStepsForTests } from './crew/chat/streamedCrewSteps';
import type { ActionRequired } from '../api';

const mocks = vi.hoisted(() => ({ confirm: vi.fn(), browser: true }));
vi.mock('../api', () => ({ confirmToolAction: mocks.confirm }));
vi.mock('../utils/surface', () => ({ isBrowserSurface: () => mocks.browser }));
vi.mock('../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-Caller-Provider': 'synthetic-provider' }),
}));
vi.mock('./settings/permission/PermissionModal', () => ({ default: () => null }));
let sequence = 0;

function show(folder = true, id = `folder-browser-${sequence++}`) {
  const action = {
    type: 'actionRequired',
    data: {
      actionType: 'toolConfirmation',
      id,
      toolName: folder ? 'filesystem__folder_access' : 'skills__removeSkillPackage',
      arguments: {},
      prompt: 'External folder access',
      preview: folder
        ? {
            kind: 'folderAccess',
            folder: '/synthetic/results',
            access: 'read-only',
            files: ['/synthetic/results/completed.csv'],
            descendants: true,
            onceDescendants: false,
            actionId: 'action',
          }
        : undefined,
    },
  } as ActionRequired & { type: 'actionRequired' };
  return render(
    <ToolConfirmation
      sessionId="synthetic-chat"
      isCancelledMessage={false}
      isClicked={false}
      actionRequiredContent={action}
    />
  );
}

beforeEach(() => {
  resetStreamedCrewStepsForTests();
  mocks.browser = true;
  mocks.confirm.mockReset().mockResolvedValue({ data: { status: 'delivered' } });
});

describe('folder-scoped browser approval', () => {
  it('drops the pending key and folder details when another client answers', () => {
    show(true, 'observed-folder');
    fireEvent.change(screen.getByLabelText('Folder approval key'), {
      target: { value: 'unused-folder-key' },
    });
    act(() => noteCardEnded('synthetic-chat', 'observed-folder', 'answered'));
    expect(screen.getByText(/already answered/)).toBeInTheDocument();
    expect(screen.queryByLabelText('Folder approval key')).toBeNull();
    expect(screen.queryByRole('button')).toBeNull();
    expect(document.body.textContent).not.toMatch(
      /unused-folder-key|synthetic\/results|completed\.csv/
    );
    expect(mocks.confirm).not.toHaveBeenCalled();
  });

  it('uses a transient scoped key and sends a session decision once', async () => {
    show();
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    expect(screen.getByTestId('folder-access-preview')).toHaveTextContent('backend restarts');
    expect(screen.getByTestId('folder-access-preview')).not.toHaveTextContent('desktop app quits');
    // What a grant covers and how long it lasts is the question's info icon now (owner,
    // 2026-11-13), and a browser's grant outlives the page, not the desktop app.
    const about = screen.getByRole('button', { name: 'About this folder access' });
    expect(about).toHaveAccessibleDescription(/backend restarts/);
    expect(about).not.toHaveAccessibleDescription(/desktop app quits/);
    // Two sentences at most (design.md 9.16): the scope with Allow once, then the lifetime.
    expect(about).toHaveAccessibleDescription(
      /^Read-only access, including subfolders; Allow once covers only this operation's files\. Session grants expire/
    );
    expect(about.getAttribute('aria-describedby')).toBeTruthy();
    const help = document.getElementById(about.getAttribute('aria-describedby') ?? '');
    expect(help?.textContent?.match(/[.!?](\s|$)/g)).toHaveLength(2);
    const key = screen.getByLabelText('Folder approval key');
    expect(key).toHaveAccessibleName('Folder approval key');
    expect(key).toHaveAccessibleDescription(/separate key set with/);
    const allow = screen.getByRole('button', { name: 'Allow for this session' });
    expect(allow).toBeDisabled();
    // Each decision says what it does on hover, and as its accessible description, so no
    // paragraph above the buttons is needed to tell them apart (owner, 2026-11-13).
    expect(allow).toHaveAccessibleDescription(/until the session grant expires/);
    expect(screen.getByRole('button', { name: 'Allow once' })).toHaveAccessibleDescription(
      /only its listed files, this time only/
    );
    expect(screen.getByRole('button', { name: 'Deny' })).toHaveAccessibleDescription(
      /Refuses this folder/
    );
    expect(screen.getByRole('button', { name: 'Cancel operation' })).toHaveAccessibleDescription(
      /without recording an answer/
    );
    fireEvent.change(key, { target: { value: 'human-held-folder-key' } });
    fireEvent.click(allow);
    fireEvent.click(allow);
    await waitFor(() => expect(mocks.confirm).toHaveBeenCalledTimes(1));
    expect(mocks.confirm.mock.calls[0][0]).toMatchObject({
      headers: {
        'X-Folder-Access-Key': 'human-held-folder-key',
        'X-Caller-Provider': 'synthetic-provider',
      },
      body: { sessionId: 'synthetic-chat', action: 'allow_session' },
    });
    expect(mocks.confirm.mock.calls[0][0].headers).not.toHaveProperty('X-User-Action');
    await waitFor(() => expect(screen.queryByLabelText('Folder approval key')).toBeNull());
    expect(screen.queryByRole('button', { name: 'Change' })).toBeNull();
  });

  it('clears a refused key and keeps the pending card retryable', async () => {
    mocks.confirm.mockResolvedValueOnce({
      error: { reason: 'unproven', error: 'Enter the separate folder approval key.' },
    });
    show();
    fireEvent.change(screen.getByLabelText('Folder approval key'), {
      target: { value: 'wrong-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Allow once' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Enter the separate folder approval key.'
    );
    expect(screen.getByLabelText('Folder approval key')).toHaveValue('');
    fireEvent.change(screen.getByLabelText('Folder approval key'), {
      target: { value: 'human-held-folder-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Allow once' }));
    await waitFor(() => expect(mocks.confirm).toHaveBeenCalledTimes(2));
  });

  // An error that just happened keeps its first line; what to check is its info icon.
  it('says a refusal the daemon did not explain in one line, with what to check on hover', async () => {
    mocks.confirm.mockResolvedValueOnce({ error: { reason: 'unproven' } });
    show();
    fireEvent.change(screen.getByLabelText('Folder approval key'), {
      target: { value: 'wrong-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Allow once' }));
    const alert = await screen.findByRole('alert');
    expect(alert.querySelector('p')?.firstChild?.textContent).toBe('Folder approval was refused.');
    expect(screen.getByRole('button', { name: 'About this refusal' })).toHaveAccessibleDescription(
      /Check the separate approval key and try again; this operation remains pending\./
    );
  });

  it('can decline without a key and cannot use the folder channel for unrelated protected actions', async () => {
    const card = show();
    fireEvent.click(screen.getByRole('button', { name: 'Deny' }));
    await waitFor(() => expect(mocks.confirm).toHaveBeenCalledTimes(1));
    expect(mocks.confirm.mock.calls[0][0].headers).not.toHaveProperty('X-Folder-Access-Key');
    card.unmount();
    show(false);
    expect(screen.queryByLabelText('Folder approval key')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Allow once' })).toBeNull();
  });
});
