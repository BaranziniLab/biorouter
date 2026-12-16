import { StrictMode } from 'react';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const api = vi.hoisted(() => ({ getSession: vi.fn(), setFigureLook: vi.fn() }));
const toastWarning = vi.hoisted(() => vi.fn());
vi.mock('../api', () => api);
vi.mock('../toasts', () => ({ toastWarning }));
vi.mock('../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));

import {
  keptFigure,
  resetFigureLooksForTests,
  toggleQuickLook,
  useFigureLooks,
  useQuickLooks,
} from './figureLooks';

const keeps = (looks: unknown) =>
  api.getSession.mockImplementation(async () => ({
    data: { extension_data: { 'figure_looks.v1': looks } },
  }));
const sent = () => api.setFigureLook.mock.calls.map(([{ body }]) => body.quick.join(' '));
const settle = () => act(async () => void (await new Promise((done) => setTimeout(done, 0))));
const figure = (version: string, id = 'fig-1', chat = 'chat-1') =>
  keptFigure(chat, { id, callId: version });

/** One figure in an answer. */
const draw = (block: string, version: string, id?: string, chat?: string) =>
  renderHook(
    ({ earlier, version }: { earlier: boolean; version: string }) =>
      useFigureLooks(block, figure(version, id, chat), earlier),
    { initialProps: { earlier: false, version } }
  );

beforeEach(() => {
  vi.clearAllMocks();
  resetFigureLooksForTests();
  keeps({});
  api.setFigureLook.mockImplementation(async ({ body }) => ({ data: body }));
});
afterEach(() => vi.useRealTimers());

describe('the looks a person picks under a figure', () => {
  it('are read when the chat is opened, once for all its figures, with the proof of the person', async () => {
    keeps({ 'fig-1': ['other', 'larger', 'sideways'], 'fig-3': 'larger' });
    const first = draw('a', 'call-1');
    const second = draw('b', 'call-2', 'fig-2');
    const third = draw('c', 'call-3', 'fig-3');
    expect(first.result.current).toEqual({ quick: [], waiting: true, unsaved: false });
    await waitFor(() =>
      expect(first.result.current).toEqual({
        quick: ['larger', 'other'],
        waiting: false,
        unsaved: false,
      })
    );
    expect(second.result.current.quick).toEqual([]);
    expect(third.result.current.quick).toEqual([]);
    expect(api.getSession).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        path: { session_id: 'chat-1' },
        query: { metadata_only: true },
        headers: { 'X-User-Action': 'proof' },
      })
    );
  });

  it('are kept with the chat as one whole list, and belong to that chat and figure alone', async () => {
    const here = draw('a', 'call-1');
    const elsewhere = draw('b', 'call-1', 'fig-1', 'chat-2');
    const chips = renderHook(() => useQuickLooks('a'));
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    expect(here.result.current.quick).toEqual(['larger']);
    expect(chips.result.current).toEqual(['larger']);
    expect(elsewhere.result.current.quick).toEqual([]);
    await settle();
    act(() => toggleQuickLook('a', 'other'));
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    await settle();
    expect(sent()).toEqual(['larger', 'larger other', 'other']);
    expect(api.setFigureLook).toHaveBeenLastCalledWith({
      path: { session_id: 'chat-1', figure_id: 'fig-1' },
      body: { quick: ['other'] },
      headers: { 'X-User-Action': 'proof' },
      throwOnError: true,
    });
    expect(toastWarning).not.toHaveBeenCalled();
  });

  it('go out one at a time, so a second press is never overtaken by the first', async () => {
    let answer = () => {};
    api.setFigureLook.mockImplementationOnce(
      () => new Promise<void>((done) => void (answer = done))
    );
    draw('a', 'call-1');
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    act(() => toggleQuickLook('a', 'fewer'));
    act(() => toggleQuickLook('a', 'other'));
    await settle();
    expect(sent()).toEqual(['larger']);
    await act(async () => answer());
    await settle();
    expect(sent()).toEqual(['larger', 'larger fewer other']);
  });

  it('stay on the page when the chat does not take them, and the figure says so', async () => {
    // What the client throws for a plain text 403 or 404 is the text itself.
    api.setFigureLook.mockRejectedValue('There is no chat with that id.');
    const { result, unmount } = draw('a', 'call-1');
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    await settle();
    act(() => toggleQuickLook('a', 'other'));
    await settle();
    expect(result.current).toEqual({ quick: ['larger', 'other'], waiting: false, unsaved: true });
    // Beside the figure (`ScientificView.tsx`), and never in a toast.
    expect(toastWarning).not.toHaveBeenCalled();
    // Opened again, the chat shows what it kept.
    unmount();
    const again = draw('a', 'call-1');
    await settle();
    expect(again.result.current).toEqual({ quick: [], waiting: false, unsaved: false });
  });

  it('are read again when another window says that the chat keeps others', async () => {
    const other = new BroadcastChannel('biorouter:figure-looks');
    const heard = new Promise((done) => void (other.onmessage = ({ data }) => done(data)));
    const { result } = draw('a', 'call-1');
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    await expect(heard).resolves.toBe('chat-1');

    keeps({ 'fig-1': ['other'] });
    // A chat that is not on screen here is left alone, and so is a message of another shape.
    for (const said of ['chat-9', { chat: 'chat-1' }, 'chat-1']) other.postMessage(said);
    await waitFor(() => expect(result.current.quick).toEqual(['other']));
    expect(api.getSession).toHaveBeenCalledTimes(2);
    other.close();
  });

  it('end with the version they were picked for, and what the chat keeps is read again', async () => {
    keeps({ 'fig-1': ['larger'] });
    const old = draw('a', 'call-1');
    await settle();
    expect(old.result.current.quick).toEqual(['larger']);

    // The model drew it again: the daemon made the look the figure's own and took it off the chat.
    keeps({});
    const chips = renderHook(() => useQuickLooks('a'));
    old.rerender({ earlier: true, version: 'call-1' });
    const next = draw('b', 'call-2');
    expect(next.result.current.quick).toEqual([]);
    expect(old.result.current.quick).toEqual(['larger']);
    await settle();
    expect(api.getSession).toHaveBeenCalledTimes(2);
    expect(next.result.current.quick).toEqual([]);
    // The figure being read stays as it is, and a choice goes to the version the chat shows now.
    expect(old.result.current.quick).toEqual(['larger']);
    expect(chips.result.current).toEqual([]);
    act(() => toggleQuickLook('a', 'other'));
    await settle();
    expect(next.result.current.quick).toEqual(['other']);
    expect(old.result.current.quick).toEqual(['larger']);
    expect(sent()).toEqual(['other']);
    // An earlier version that is looked at later is as it was made.
    const shown = renderHook(() => useFigureLooks('c', figure('call-1'), true));
    expect(shown.result.current).toEqual({ quick: [], waiting: false, unsaved: false });
  });

  it('are not undone by a read that was asked for before the press', async () => {
    let answer = (_: unknown) => {};
    api.getSession.mockImplementationOnce(() => new Promise((done) => void (answer = done)));
    const { result } = draw('a', 'call-1');
    await settle();
    act(() => toggleQuickLook('a', 'larger'));
    await settle();
    await act(async () => answer({ data: { extension_data: { 'figure_looks.v1': {} } } }));
    expect(result.current.quick).toEqual(['larger']);
  });

  it('hold a figure back for a moment only when the chat is slow or out of reach', async () => {
    api.getSession.mockRejectedValueOnce('refused');
    const refused = draw('a', 'call-1');
    await settle();
    expect(refused.result.current).toEqual({ quick: [], waiting: false, unsaved: false });

    vi.useFakeTimers();
    api.getSession.mockImplementationOnce(() => new Promise(() => {}));
    const slow = draw('b', 'call-1', 'fig-1', 'chat-2');
    await act(async () => {});
    expect(slow.result.current.waiting).toBe(true);
    act(() => void vi.advanceTimersByTime(700));
    expect(slow.result.current.waiting).toBe(false);
  });

  it('last as long as the chart is on screen when it has no id to keep them by', async () => {
    const { result, unmount } = renderHook(() => useFigureLooks('a'));
    expect(result.current.waiting).toBe(false);
    act(() => toggleQuickLook('a', 'larger'));
    expect(result.current.quick).toEqual(['larger']);
    unmount();
    expect(renderHook(() => useFigureLooks('a')).result.current.quick).toEqual([]);
    expect(api.getSession).not.toHaveBeenCalled();
    expect(api.setFigureLook).not.toHaveBeenCalled();
  });

  it('are asked for once by a figure that is mounted twice', async () => {
    renderHook(() => useFigureLooks('a', figure('call-1')), { wrapper: StrictMode });
    await settle();
    expect(api.getSession).toHaveBeenCalledTimes(1);
  });

  it('are kept only for a page with an id, in a chat of this computer', () => {
    expect(keptFigure('chat-1', { id: 'fig-1', callId: 'c' })).toEqual({
      chat: 'chat-1',
      figure: 'fig-1',
      version: 'c',
    });
    expect(keptFigure('chat-1', { callId: 'c' })).toBeUndefined();
    expect(keptFigure('shared:token', { id: 'fig-1', callId: 'c' })).toBeUndefined();
    expect(keptFigure(undefined, { id: 'fig-1', callId: 'c' })).toBeUndefined();
  });
});
