import { describe, expect, it } from 'vitest';
import { fieldsInClosedRoots, type PiercedNode } from './closedRoots';

const el = (id: number, localName: string, more: Partial<PiercedNode> = {}): PiercedNode => ({
  nodeType: 1,
  nodeName: localName.toUpperCase(),
  localName,
  backendNodeId: id,
  ...more,
});
const root = (id: number, mode: string, children: PiercedNode[]): PiercedNode => ({
  nodeType: 11,
  nodeName: '#document-fragment',
  backendNodeId: id,
  shadowRootType: mode,
  children,
});

describe('the fields of closed shadow roots', () => {
  it('are controls, editable boxes and elements that say what is typed in them', () => {
    const inside = [
      el(10, 'input'),
      el(11, 'div', { attributes: ['class', 'x', 'contenteditable', 'true'] }),
      el(12, 'div', { attributes: ['role', 'textbox'] }),
      el(13, 'x-otp', { attributes: ['autocomplete', 'one-time-code'] }),
      el(14, 'div', { attributes: ['role', 'button'] }),
      el(15, 'p', { attributes: ['title', 'contenteditable'] }),
    ];
    const page = el(1, 'body', {
      children: [
        el(2, 'input'),
        el(3, 'x-shut', { shadowRoots: [root(4, 'closed', inside)] }),
        el(5, 'x-open', { shadowRoots: [root(6, 'open', [el(7, 'input')])] }),
      ],
    });
    const found = fieldsInClosedRoots(page).map((field) => field.backendNodeId);
    expect(found.sort()).toEqual([10, 11, 12, 13]);
  });
});
