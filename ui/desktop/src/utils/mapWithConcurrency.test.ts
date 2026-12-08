import { describe, it, expect } from 'vitest';
import { mapWithConcurrency } from './mapWithConcurrency';

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

describe('mapWithConcurrency', () => {
  it('answers in the order of the items, whatever order the calls finish in', async () => {
    const items = [5, 1, 4, 2, 3];
    const answers = await mapWithConcurrency(items, 2, async (item) => {
      for (let i = 0; i < item; i++) await tick();
      return item * 10;
    });
    expect(answers).toEqual([50, 10, 40, 20, 30]);
  });

  it('never has more than `limit` calls in flight, and uses all of them', async () => {
    let inFlight = 0;
    let peak = 0;
    await mapWithConcurrency(
      Array.from({ length: 50 }, (_, i) => i),
      4,
      async () => {
        inFlight++;
        peak = Math.max(peak, inFlight);
        await tick();
        inFlight--;
      }
    );
    expect(peak).toBe(4);
  });

  it('passes each index once', async () => {
    const seen: number[] = [];
    await mapWithConcurrency(['a', 'b', 'c'], 8, async (_item, index) => {
      seen.push(index);
    });
    expect(seen.sort()).toEqual([0, 1, 2]);
  });

  it('answers an empty list with an empty list', async () => {
    expect(await mapWithConcurrency([], 4, async () => 1)).toEqual([]);
  });

  it('treats a limit below one as one', async () => {
    for (const limit of [0, -3, Number.NaN]) {
      let inFlight = 0;
      let peak = 0;
      const answers = await mapWithConcurrency([1, 2, 3], limit, async (item) => {
        inFlight++;
        peak = Math.max(peak, inFlight);
        await tick();
        inFlight--;
        return item;
      });
      expect(answers).toEqual([1, 2, 3]);
      expect(peak).toBe(1);
    }
  });

  it('rejects with the first failure and starts nothing after it', async () => {
    const started: number[] = [];
    await expect(
      mapWithConcurrency([0, 1, 2, 3, 4, 5], 1, async (item) => {
        started.push(item);
        if (item === 2) throw new Error('boom');
        return item;
      })
    ).rejects.toThrow('boom');
    expect(started).toEqual([0, 1, 2]);
  });
});
