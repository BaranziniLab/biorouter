import { describe, expect, it } from 'vitest';
import { chatTabLayout } from './chatTabLayout';

describe('whole chat tabs', () => {
  it('restores all three tabs on the exact pixel the chevron can leave', () => {
    // 8px leading inset + 3 × 136 + 2 × 4 + 8 before New chat + 28
    expect(chatTabLayout(459, 3, true)).toEqual({
      overflow: true,
      tabWidth: 189,
      pitch: 193,
      stripWidth: 390,
    });
    expect(chatTabLayout(460, 3, true)).toEqual({
      overflow: false,
      tabWidth: 136,
      pitch: 140,
      stripWidth: 424,
    });
  });

  it('yields below the floor for one whole tab and caps wide tabs at 240', () => {
    expect(chatTabLayout(150, 1, true)).toMatchObject({ overflow: false, tabWidth: 106 });
    expect(chatTabLayout(150, 2, true)).toMatchObject({ overflow: true, tabWidth: 74 });
    expect(chatTabLayout(1000, 2, true)).toMatchObject({ tabWidth: 240, stripWidth: 492 });
    expect(chatTabLayout(0, 2, true).tabWidth).toBe(1);
  });
});
