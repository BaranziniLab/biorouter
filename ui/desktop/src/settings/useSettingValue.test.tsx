import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { SettingDelta } from '../api';
import { recall, remember } from '../components/settings/lastKnown';
import {
  SETTING_CHANGED_EVENT,
  announceSettingChanges,
  daemonSettingChanges,
  handleSettingDeltas,
  parseSettingDeltaId,
  settingChangeConcerns,
  useSettingRevision,
  useSettingValue,
  type SettingChangedDetail,
} from './useSettingValue';

const daemon = (id: string, over: Partial<SettingDelta> = {}): SettingDelta => ({
  id,
  owner: 'daemon',
  ...over,
});

/**
 * The window's side of a daemon-owned setting change (agent-settings design, "Live
 * propagation"): forget, re-read once, then tell the rows. Window-owned and main-owned deltas
 * are the window applier's, so nothing here touches them.
 */
describe('handleSettingDeltas', () => {
  it('forgets, re-reads the config once, then announces every moved id once', async () => {
    remember('approvalMode', 'auto');
    remember('maxTurns', 40);
    const order: string[] = [];
    const announce = vi.fn((detail: SettingChangedDetail) => {
      order.push(`announce ${detail.ids.join(',')}`);
    });
    const rereadConfig = vi.fn(async () => {
      order.push(`reread approvalMode=${String(recall('approvalMode'))}`);
    });

    const detail = await handleSettingDeltas(
      [
        daemon('approvals.mode', { changeId: 'c1' }),
        daemon('approvals.max_turns', { changeId: 'c1' }),
        daemon('approvals.mode', { changeId: 'c1' }),
      ],
      { rereadConfig, announce }
    );

    expect(rereadConfig).toHaveBeenCalledTimes(1);
    expect(order).toEqual([
      'reread approvalMode=undefined',
      'announce approvals.mode,approvals.max_turns',
    ]);
    expect(detail?.changes).toEqual([
      { id: 'approvals.mode', changeId: 'c1' },
      { id: 'approvals.max_turns', changeId: 'c1' },
    ]);
    expect(recall('maxTurns')).toBeUndefined();
  });

  it('leaves window-owned, main-owned and unknown ids alone, and then reads nothing', async () => {
    remember('spellcheck', true);
    const rereadConfig = vi.fn(async () => {});
    const announce = vi.fn();

    const detail = await handleSettingDeltas(
      [
        { id: 'display.spellcheck', owner: 'main', value: false, group: 'spellcheck' },
        { id: 'appearance.mode', owner: 'appWindow', value: 'dark', group: 'appearance' },
        daemon('a.setting.from_a_newer_daemon'),
      ],
      { rereadConfig, announce }
    );

    expect(detail).toBeNull();
    expect(rereadConfig).not.toHaveBeenCalled();
    expect(announce).not.toHaveBeenCalled();
    expect(recall('spellcheck')).toBe(true);
  });

  it('keeps the key of a keyed family and the chat of a chat-scoped id', () => {
    expect(parseSettingDeltaId('approvals.tool_permission[developer__shell]')).toEqual({
      id: 'approvals.tool_permission',
      key: 'developer__shell',
    });
    expect(parseSettingDeltaId('approvals.mode')).toEqual({ id: 'approvals.mode' });
    expect(
      daemonSettingChanges([
        daemon('approvals.tool_permission[developer__shell]'),
        daemon('approvals.tool_permission[memory__remember]'),
        daemon('this_chat.auto_compaction', { sessionId: 's1' }),
        daemon('this_chat.auto_compaction', { sessionId: 's2' }),
      ])
    ).toEqual([
      { id: 'approvals.tool_permission', key: 'developer__shell' },
      { id: 'approvals.tool_permission', key: 'memory__remember' },
      { id: 'this_chat.auto_compaction', sessionId: 's1' },
      { id: 'this_chat.auto_compaction', sessionId: 's2' },
    ]);
  });

  it('applies a chat-scoped change only where that chat is open', () => {
    const detail: SettingChangedDetail = {
      ids: ['this_chat.auto_compaction'],
      changes: [{ id: 'this_chat.auto_compaction', sessionId: 's1' }],
    };
    expect(settingChangeConcerns(detail, ['this_chat.auto_compaction'], 's1')).toBe(true);
    expect(settingChangeConcerns(detail, ['this_chat.auto_compaction'], 's2')).toBe(false);
    expect(settingChangeConcerns(detail, ['this_chat.auto_compaction'])).toBe(false);
    expect(settingChangeConcerns(detail, ['approvals.mode'], 's1')).toBe(false);
  });
});

describe('the rows', () => {
  it('useSettingRevision counts only the ids it watches', () => {
    const { result } = renderHook(() => useSettingRevision('approvals.mode'));
    expect(result.current).toBe(0);
    act(() =>
      announceSettingChanges({
        ids: ['approvals.max_turns'],
        changes: [{ id: 'approvals.max_turns' }],
      })
    );
    expect(result.current).toBe(0);
    act(() =>
      announceSettingChanges({ ids: ['approvals.mode'], changes: [{ id: 'approvals.mode' }] })
    );
    expect(result.current).toBe(1);
  });

  it('useSettingValue reads on mount and again when the daemon says it moved', async () => {
    let stored = 'approve';
    const read = vi.fn(async () => stored);
    const { result } = renderHook(() =>
      useSettingValue('approvals.mode', read, { lastKnown: 'approvalMode' })
    );
    await waitFor(() => expect(result.current.value).toBe('approve'));
    expect(recall('approvalMode')).toBe('approve');

    stored = 'auto';
    act(() =>
      window.dispatchEvent(
        new CustomEvent<SettingChangedDetail>(SETTING_CHANGED_EVENT, {
          detail: { ids: ['approvals.mode'], changes: [{ id: 'approvals.mode' }] },
        })
      )
    );
    await waitFor(() => expect(result.current.value).toBe('auto'));
    expect(read).toHaveBeenCalledTimes(2);
  });

  it('a value the person sets wins over a read still in flight', async () => {
    let release: (value: string) => void = () => {};
    const read = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          release = resolve;
        })
    );
    const { result } = renderHook(() => useSettingValue('approvals.mode', read));
    act(() => result.current.set('smart_approve'));
    await act(async () => release('approve'));
    expect(result.current.value).toBe('smart_approve');
  });

  it('a failed read keeps the last answer', async () => {
    remember('approvalMode', 'chat');
    const read = vi.fn(async () => {
      throw new Error('daemon away');
    });
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { result } = renderHook(() =>
      useSettingValue('approvals.mode', read, { lastKnown: 'approvalMode' })
    );
    await waitFor(() => expect(read).toHaveBeenCalled());
    expect(result.current.value).toBe('chat');
    warn.mockRestore();
  });
});
