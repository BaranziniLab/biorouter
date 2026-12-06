import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import UserMessage from './UserMessage';
import type { Message } from '../api';
import { transcriptCopy } from './transcript/copy';

// Models PR 4, decision 8: the message editor holds an edit that carries a provider key shape
// with the composer's warning and Send anyway, because an edit is sent like a message.

const message: Message = {
  id: 'message-1',
  role: 'user',
  created: 1,
  content: [{ type: 'text', text: 'original prompt' }],
  metadata: { userVisible: true, agentVisible: true },
};

// Built, never literal: a repository scanner would flag a key-shaped literal.
const KEY_EDIT = `use gsk_${'b'.repeat(40)} for this`;

beforeEach(() => {
  Object.assign(window, { electron: { logInfo: vi.fn() } });
});

const openEditor = () => {
  const onMessageUpdate = vi.fn();
  render(<UserMessage message={message} onMessageUpdate={onMessageUpdate} />);
  fireEvent.click(screen.getByRole('button', { name: /edit message:/i }));
  return {
    onMessageUpdate,
    box: screen.getByRole('textbox', { name: 'Edit message content' }),
  };
};

describe('an edit holding a provider key shape', () => {
  it('is held with the warning, and Send anyway saves it the way the person chose', () => {
    const { onMessageUpdate, box } = openEditor();
    fireEvent.change(box, { target: { value: KEY_EDIT } });
    fireEvent.click(screen.getByRole('button', { name: transcriptCopy.edit.saveAsNew }));

    expect(screen.getByTestId('edit-key-paste-notice')).toHaveTextContent(
      'This looks like a key for Groq.'
    );
    expect(onMessageUpdate).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Send anyway' }));
    expect(onMessageUpdate).toHaveBeenCalledWith('message-1', KEY_EDIT, 'diverge');
  });

  it('asks again after the edit changes', () => {
    const { onMessageUpdate, box } = openEditor();
    fireEvent.change(box, { target: { value: KEY_EDIT } });
    fireEvent.click(screen.getByRole('button', { name: transcriptCopy.edit.save }));
    expect(screen.getByTestId('edit-key-paste-notice')).toBeInTheDocument();

    fireEvent.change(box, { target: { value: `${KEY_EDIT} now` } });
    expect(screen.queryByTestId('edit-key-paste-notice')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: transcriptCopy.edit.save }));
    expect(screen.getByTestId('edit-key-paste-notice')).toBeInTheDocument();
    expect(onMessageUpdate).not.toHaveBeenCalled();
  });

  it('leaves an ordinary edit alone', () => {
    const { onMessageUpdate, box } = openEditor();
    fireEvent.change(box, { target: { value: 'updated prompt' } });
    fireEvent.click(screen.getByRole('button', { name: transcriptCopy.edit.save }));
    expect(onMessageUpdate).toHaveBeenCalledWith('message-1', 'updated prompt', 'edit');
    expect(screen.queryByTestId('edit-key-paste-notice')).not.toBeInTheDocument();
  });
});
