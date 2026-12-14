import { describe, it, expect, vi } from 'vitest';
import { render } from '@testing-library/react';
import { ChatTabStrip } from './ChatTabStrip';
import { ChatTab, firstLeaf, GroupLayout } from './chatGroupsTypes';
import {
  getTitlebarControlReserve,
  TITLEBAR_CONTROL_RESERVE_PROPERTY,
} from '../Layout/TitlebarControls';

/** The control reserve must survive scrolling and stay outside draggable regions. */
const TAB: ChatTab = {
  tabId: 'tab-1',
  sessionId: 's1',
  title: 'Cohort',
  userSetName: false,
};

function renderStrip(reserveTitlebar: boolean) {
  return render(
    <ChatTabStrip
      tabs={[TAB]}
      activeTabId="tab-1"
      runningSessionIds={[]}
      onSelect={vi.fn()}
      onClose={vi.fn()}
      onReorder={vi.fn()}
      reserveTitlebar={reserveTitlebar}
    />
  );
}

describe('ChatTabStrip — first pane titlebar reserve', () => {
  it('starts the tablist after the controls and the first tab at 112px on macOS', () => {
    const { getByTestId } = renderStrip(true);
    expect(getTitlebarControlReserve(true)).toBe(112);
    expect(getTitlebarControlReserve(false)).toBe(52);
    expect(getByTestId('chat-tab-strip-reserve').style.marginLeft).toBe(
      `calc(var(${TITLEBAR_CONTROL_RESERVE_PROPERTY}, 112px) - 8px)`
    );
  });

  it.each([true, false])('keeps the reserve outside the scroll box (%s)', (reserve) => {
    const { getByTestId } = renderStrip(reserve);
    const strip = getByTestId('chat-tab-strip');
    const wrap = getByTestId('chat-tab-strip-reserve');
    expect(wrap.contains(strip)).toBe(true);
    expect(wrap).not.toBe(strip);
    expect(wrap.style.paddingLeft).toBe('');
    expect(strip.style.paddingLeft).toBe('');
  });
});

describe('firstLeaf — the reserve is aimed by a TREE WALK, never an index', () => {
  it('a row split reserves for the LEFT group only', () => {
    const layout: GroupLayout = {
      kind: 'branch',
      dir: 'row',
      sizes: [0.5, 0.5],
      children: [
        { kind: 'leaf', groupId: 'left' },
        { kind: 'leaf', groupId: 'right' },
      ],
    };
    expect(firstLeaf(layout)).toBe('left');
  });

  it('a COL split reserves for the TOP group only — the case an index gets wrong', () => {
    // Both groups sit at x=0 in a column split. An x-based or index-based
    // predicate would reserve for both (or the wrong one); only the TOP strip
    // actually collides with the traffic lights.
    const layout: GroupLayout = {
      kind: 'branch',
      dir: 'col',
      sizes: [0.5, 0.5],
      children: [
        { kind: 'leaf', groupId: 'top' },
        { kind: 'leaf', groupId: 'bottom' },
      ],
    };
    expect(firstLeaf(layout)).toBe('top');
    expect(firstLeaf(layout)).not.toBe('bottom');
  });

  it('a DEPTH-2 tree: the reserve follows children[0] all the way down', () => {
    // col[ row[a, b], c ] — the layout you get by splitting right, then
    // splitting the whole thing down. `a` is the only strip against the traffic
    // lights: `b` is to its right, `c` is below both.
    //
    // This is the shape that kills every shortcut. leafGroupIds(layout)[0] would
    // happen to be right here, so that is not what makes the test useful — what
    // makes it useful is `c`: a predicate that looked at the ROOT's first child
    // and stopped (or that reserved for every leaf at x=0) gets `c` wrong,
    // because `c` is at x=0 too and must NOT reserve.
    const layout: GroupLayout = {
      kind: 'branch',
      dir: 'col',
      sizes: [0.5, 0.5],
      children: [
        {
          kind: 'branch',
          dir: 'row',
          sizes: [0.5, 0.5],
          children: [
            { kind: 'leaf', groupId: 'a' },
            { kind: 'leaf', groupId: 'b' },
          ],
        },
        { kind: 'leaf', groupId: 'c' },
      ],
    };
    expect(firstLeaf(layout)).toBe('a');
    expect(firstLeaf(layout)).not.toBe('b');
    // `c` sits at x=0, exactly like `a`. It must not reserve.
    expect(firstLeaf(layout)).not.toBe('c');
  });

  it('a branch with no children throws rather than silently reserving nothing', () => {
    // A corrupt or half-written persisted tree must be LOUD here. Returning a
    // sentinel would mean no strip matches the reserved id and the reserve
    // silently never applies — which is the exact failure mode card Pi is about.
    const layout: GroupLayout = { kind: 'branch', dir: 'row', sizes: [], children: [] };
    expect(() => firstLeaf(layout)).toThrow(/no children/);
  });

  it('renders the reserve for the first leaf and NOT for its sibling', () => {
    // End-to-end through the component: the shell aims the reserve with
    // firstLeaf, so simulate both groups' strips and assert only one reserves.
    const layout: GroupLayout = {
      kind: 'branch',
      dir: 'col',
      sizes: [0.5, 0.5],
      children: [
        { kind: 'leaf', groupId: 'top' },
        { kind: 'leaf', groupId: 'bottom' },
      ],
    };
    const reserved = firstLeaf(layout);

    const top = renderStrip(reserved === 'top');
    expect(top.getByTestId('chat-tab-strip-reserve').style.marginLeft).toContain('112px');
    top.unmount();

    const bottom = renderStrip(reserved === 'bottom');
    expect(bottom.getByTestId('chat-tab-strip-reserve').style.marginLeft).toBe('8px');
  });
});
