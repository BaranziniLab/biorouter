import type { ReactNode } from 'react';
import { vi } from 'vitest';
import type { AskState } from '../a2ui/ask/types';
import { AskPaneContext, AskStateContext, createAskPane, type AskPaneParts } from '../a2ui/askPane';

/**
 * A chat pane whose questions can be answered. Every way an answer leaves it is a mock, and
 * `composer` says whether the message field has room for a question's answers and nothing in it.
 */
export function testAskPane() {
  const composer = { free: false, empty: true };
  const parts = {
    prompt: vi.fn<NonNullable<AskPaneParts['prompt']>>(() => true),
    answerWaiting: vi.fn<AskPaneParts['answerWaiting']>(async () => 'taken'),
    steer: vi.fn<AskPaneParts['steer']>(async () => true),
    draft: vi.fn<AskPaneParts['draft']>(() => true),
  };
  const pane = createAskPane(() => parts);
  pane.seat.current = {
    isFree: () => composer.free,
    isEmpty: () => composer.empty,
    focus: () => {},
  };
  return {
    pane,
    parts,
    composer,
    /** The words sent as the person's own messages so far. */
    sent: () =>
      parts.prompt.mock.calls.filter(([, , mode]) => mode === 'submit').map(([words]) => words),
    inChat: (children: ReactNode, state: AskState = 'open') => (
      <AskPaneContext.Provider value={pane}>
        <AskStateContext.Provider value={state}>{children}</AskStateContext.Provider>
      </AskPaneContext.Provider>
    ),
  };
}
