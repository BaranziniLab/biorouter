import { describe, expect, it, vi } from 'vitest';
import { createAskHost, type OpenAsk } from './askHost';

const ask = (key: string, rest: Partial<OpenAsk> = {}): OpenAsk => ({
  key,
  title: 'Which?',
  options: ['Puno', 'Lima'],
  waiting: false,
  choose: () => {},
  ...rest,
});
const settled = () => Promise.resolve();

describe('where the answers of a question are', () => {
  it('is above the composer when it is free', async () => {
    const host = createAskHost(() => true);
    const changed = vi.fn();
    host.subscribe(changed);
    host.open(ask('a'));
    expect(host.place('a')).toBe('transcript');
    await settled();
    expect(host.place('a')).toBe('composer');
    expect(host.current()?.key).toBe('a');
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it('is decided once: a composer that fills up later moves nothing', async () => {
    let free = false;
    const host = createAskHost(() => free);
    const close = host.open(ask('a'));
    await settled();
    expect(host.place('a')).toBe('transcript');
    expect(host.current()).toBeUndefined();
    free = true;
    close();
    host.open(ask('a'));
    await settled();
    expect(host.place('a')).toBe('transcript');
  });

  it('is under each question when two open together', async () => {
    const host = createAskHost(() => true);
    host.open(ask('a'));
    host.open(ask('b'));
    await settled();
    expect([host.place('a'), host.place('b')]).toEqual(['transcript', 'transcript']);
    expect(host.current()).toBeUndefined();
  });

  it('goes with the question', async () => {
    const host = createAskHost(() => true);
    const changed = vi.fn();
    const close = host.open(ask('a'));
    await settled();
    const stop = host.subscribe(changed);
    close();
    close();
    await settled();
    expect(host.current()).toBeUndefined();
    expect(changed).toHaveBeenCalledTimes(1);
    stop();
    host.open(ask('b'));
    await settled();
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it('puts a question the agent waits for first, also one with its own controls', async () => {
    const host = createAskHost(() => true);
    host.open(ask('a'));
    await settled();
    host.open(ask('w', { waiting: true, options: [] }));
    await settled();
    expect(host.current()?.key).toBe('w');
    expect(host.place('w')).toBe('transcript');
    // What was decided for the first one stays.
    expect(host.place('a')).toBe('composer');
  });
});
