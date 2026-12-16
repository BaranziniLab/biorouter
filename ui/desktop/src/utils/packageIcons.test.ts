import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { client } from '../api/client.gen';
import { CATALOG_CHANGED_EVENT } from './catalogSubscription';
import {
  readPackageIcon,
  refreshPackageIcons,
  resetPackageIconsForTests,
  usePackageIcon,
  type PackageIconKind,
} from './packageIcons';

const mark = { d: 'M2 2L14 14', stroke: 0 };
const icon = (color = '#82508e') => ({ color, marks: [mark] });

describe('reading one icon off the wire', () => {
  it('takes every icon the marketplace publishes, exactly as it is', () => {
    const file = resolve(__dirname, '../../../../landing/icons.json');
    const published = Object.entries(JSON.parse(readFileSync(file, 'utf8')).icons);
    expect(published.length).toBeGreaterThan(0);
    for (const [id, value] of published)
      expect(readPackageIcon(value), id).toEqual({ accents: [], ...(value as object) });
  });

  it.each([
    ['nothing', null],
    ['text', '<svg/>'],
    ['a list', [icon()]],
    ['no colour', { marks: [mark] }],
    ['a colour by name', icon('red')],
    ['a colour that closes the style', icon('#82508e;background:url(x)')],
    ['a short colour', icon('#abc')],
    ['three accents', { ...icon(), accents: ['#ad7208', '#ad7208', '#ad7208'] }],
    ['an accent that is not a colour', { ...icon(), accents: ['var(--x)'] }],
    ['no marks', { ...icon(), marks: [] }],
    ['eleven marks', { ...icon(), marks: Array(11).fill(mark) }],
    ['a relative path', { ...icon(), marks: [{ d: 'm2 2l1 1', stroke: 0 }] }],
    ['a path with an address', { ...icon(), marks: [{ d: 'url(#a)', stroke: 0 }] }],
    ['a path of two lines', { ...icon(), marks: [{ d: 'M2 2\nL3 3', stroke: 0 }] }],
    ['a long path', { ...icon(), marks: [{ d: 'M2 2' + 'L3 3'.repeat(500), stroke: 0 }] }],
    ['a mark with no line and no fill', { ...icon(), marks: [{ d: mark.d }] }],
    ['a line in an accent', { ...icon(), marks: [{ d: mark.d, stroke: 1 }] }],
    ['a fill in an accent it lacks', { ...icon(), marks: [{ d: mark.d, fill: 1 }] }],
    ['a fill that is text', { ...icon(), marks: [{ d: mark.d, fill: '0' }] }],
  ])('refuses %s', (_what, value) => {
    expect(readPackageIcon(value)).toBeNull();
  });
});

describe('the store', () => {
  let answers: Array<() => Response | Promise<Response>>;
  const asked = () => vi.mocked(fetch).mock.calls.length;
  const read = (kind: PackageIconKind, id: string, market?: boolean) =>
    renderHook(() => usePackageIcon(kind, id, market)).result;
  const answer = (body: object) => () => Response.json(body);
  const settled = () => act(async () => new Promise((resolve) => setTimeout(resolve, 5)));

  beforeEach(() => {
    answers = [];
    client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => (answers.length > 1 ? answers.shift()! : answers[0])())
    );
  });
  afterEach(() => {
    vi.useRealTimers();
    resetPackageIconsForTests();
    client.setConfig({ headers: { 'X-Secret-Key': null } });
    vi.unstubAllGlobals();
  });

  it("asks the app's daemon once, with its secret, however many icons are drawn", async () => {
    answers = [answer({ revision: '1', skills: { a: icon() } })];
    const [a, b] = [read('skill', 'a'), read('skill', 'b')];
    expect([a.current, b.current]).toEqual([undefined, undefined]);
    await settled();
    expect(a.current?.color).toBe('#82508e');
    expect(b.current).toBeNull();
    expect(asked()).toBe(1);
    // Through the generated client, so the address and the secret are the app's own.
    const [sent] = vi.mocked(fetch).mock.calls[0] as unknown as [Request];
    expect(sent).toBeInstanceOf(Request);
    expect([sent.method, sent.url, sent.headers.get('X-Secret-Key')]).toEqual([
      'GET',
      'http://localhost/icons',
      'test',
    ]);
  });

  it('sends nothing before the window knows its secret, and keeps every place empty', async () => {
    client.setConfig({ headers: { 'X-Secret-Key': null } });
    const a = read('skill', 'a');
    await settled();
    expect(asked()).toBe(0);
    expect(a.current).toBeUndefined();
  });

  it('finds an item where the daemon files it', async () => {
    const at = (n: number) => icon('#00000' + n);
    answers = [
      answer({
        revision: '1',
        skills: { both: at(1) },
        bundles: { both: at(2), 'knowledge-bases': at(3) },
        extensions: { spokeagent: at(4) },
        workflows: { 'a/b.yaml': at(5) },
        applications: { app: at(6) },
        market: { 'skill:listed': at(7), 'extension:listed': at(8) },
      }),
    ];
    const found = [
      read('skill', 'both'),
      read('bundle', 'both'),
      read('skill', 'knowledge-bases'),
      // Its id now, for a configuration that keeps the id it had.
      read('extension', 'spoke'),
      read('workflow', 'a/b.yaml'),
      read('application', 'app'),
      read('skill', 'listed', true),
      read('extension', 'listed', true),
    ];
    const none = [read('skill', 'listed'), read('bundle', 'x'), read('skill', 'constructor')];
    await settled();
    expect(found.map(({ current }) => current?.color)).toEqual(
      [1, 2, 3, 4, 5, 6, 7, 8].map((n) => at(n).color)
    );
    expect(none.map(({ current }) => current)).toEqual([null, null, null]);
  });

  it('draws nothing new while the revision is the same, and the change when it is not', async () => {
    answers = [answer({ revision: '1', skills: { a: icon() } })];
    const a = read('skill', 'a');
    await settled();
    const first = a.current;
    window.dispatchEvent(new Event('focus'));
    await settled();
    expect(asked()).toBe(2);
    expect(a.current).toBe(first);
    answers = [answer({ revision: '2', skills: { a: icon('#ad7208') } })];
    window.dispatchEvent(new CustomEvent(CATALOG_CHANGED_EVENT));
    await settled();
    expect(a.current?.color).toBe('#ad7208');
  });

  it('asks once more when the catalog changes while an answer is on its way', async () => {
    let send: (response: Response) => void = () => {};
    answers = [
      () => new Promise((resolve) => (send = resolve)),
      answer({ revision: '2', skills: { a: icon('#ad7208') } }),
    ];
    const a = read('skill', 'a');
    await settled();
    refreshPackageIcons();
    window.dispatchEvent(new CustomEvent(CATALOG_CHANGED_EVENT));
    expect(asked()).toBe(1);
    send(Response.json({ revision: '1', skills: { a: icon() } }));
    await settled();
    expect(asked()).toBe(2);
    expect(a.current?.color).toBe('#ad7208');
  });

  it('takes an older daemon and a failure quietly, and asks again only at the next moment', async () => {
    const said = [vi.spyOn(console, 'error'), vi.spyOn(console, 'warn')];
    answers = [
      () => new Response('', { status: 404 }),
      () => Promise.reject(new TypeError('Failed to fetch')),
      () => new Response('<html>', { status: 200 }),
      answer({ revision: '1', skills: { a: icon() } }),
      () => new Response('', { status: 404 }),
    ];
    const a = read('skill', 'a');
    for (const times of [1, 2, 3]) {
      await settled();
      expect(asked()).toBe(times);
      // No answer says what the item has, so it draws its plain mark.
      expect(a.current).toBeNull();
      window.dispatchEvent(new Event('focus'));
    }
    await settled();
    expect(a.current?.color).toBe('#82508e');
    // What was drawn stays when a later one fails.
    refreshPackageIcons();
    await settled();
    expect(a.current?.color).toBe('#82508e');
    for (const spy of said) expect(spy).not.toHaveBeenCalled();
  });

  /**
   * A body that names no revision, an empty one included, is no answer: nothing in it is drawn, and
   * every place draws its plain mark until an answer comes.
   */
  it('takes nothing from an answer that names no revision', async () => {
    answers = [
      () => new Response(null, { status: 200 }),
      answer({}),
      answer({ revision: 1, skills: { a: icon() } }),
      () => new Response('{"skills":{}}', { headers: { 'Content-Type': 'text/plain' } }),
      answer({ revision: '1', skills: { a: icon() } }),
    ];
    const [a, b] = [read('skill', 'a'), read('skill', 'b')];
    for (const times of [1, 2, 3, 4]) {
      await settled();
      expect(asked()).toBe(times);
      expect([a.current, b.current]).toEqual([null, null]);
      window.dispatchEvent(new Event('focus'));
    }
    await settled();
    expect([a.current?.color, b.current]).toEqual(['#82508e', null]);
  });

  /**
   * A failed ask is not the end: every place draws its kind's plain mark, as an item with no icon
   * does, and the next moment asks again. Before the first ask comes back, the place stays empty.
   */
  it.each([404, 500])(
    'draws the plain mark after a %i, and the icon a later answer brings',
    async (status) => {
      let send: (response: Response) => void = () => {};
      answers = [
        () => new Promise((resolve) => (send = resolve)),
        answer({ revision: '1', skills: { a: icon() } }),
      ];
      const [a, b] = [read('skill', 'a'), read('skill', 'b')];
      await settled();
      expect([a.current, b.current]).toEqual([undefined, undefined]);
      send(new Response('', { status }));
      await settled();
      expect([a.current, b.current]).toEqual([null, null]);

      window.dispatchEvent(new CustomEvent(CATALOG_CHANGED_EVENT));
      await settled();
      expect(asked()).toBe(2);
      expect([a.current?.color, b.current]).toEqual(['#82508e', null]);
    }
  );

  it('keeps what a pending answer drew, and the plain mark elsewhere, when the next ask fails', async () => {
    vi.useFakeTimers();
    answers = [
      answer({ revision: '1', pending: true, skills: { a: icon() } }),
      () => new Response('', { status: 500 }),
    ];
    const [a, b] = [read('skill', 'a'), read('skill', 'b')];
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect([a.current?.color, b.current]).toEqual(['#82508e', undefined]);
    await act(() => vi.advanceTimersByTimeAsync(250));
    expect(asked()).toBe(2);
    expect([a.current?.color, b.current]).toEqual(['#82508e', null]);
  });

  it('asks again while the answer is pending, and knows what is missing only at the end', async () => {
    vi.useFakeTimers();
    answers = [
      answer({ revision: '1', pending: true, skills: { a: icon() } }),
      answer({ revision: '2', pending: true, skills: { b: icon() } }),
      answer({ revision: '3', skills: { a: icon(), b: icon() } }),
    ];
    const [a, b, c] = ['a', 'b', 'c'].map((id) => read('skill', id));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect([a, b, c].map(({ current }) => current?.color)).toEqual([
      '#82508e',
      undefined,
      undefined,
    ]);
    expect(c.current).toBeUndefined();
    await act(() => vi.advanceTimersByTimeAsync(250));
    expect([a, b].map(({ current }) => current?.color)).toEqual(['#82508e', '#82508e']);
    expect(c.current).toBeUndefined();
    await act(() => vi.advanceTimersByTimeAsync(250));
    expect(c.current).toBeNull();
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(asked()).toBe(3);
  });

  it('stops asking a daemon that is always pending', async () => {
    vi.useFakeTimers();
    answers = [answer({ revision: '1', pending: true, skills: {} })];
    const a = read('skill', 'a');
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(asked()).toBe(20);
    expect(a.current).toBeNull();
  });

  it('keeps what the daemon sends under an inherited name out of the answer', async () => {
    answers = [() => new Response('{"revision":"1","skills":{"__proto__":{"a":1}}}')];
    const found = ['a', 'toString', '__proto__'].map((id) => read('skill', id));
    await waitFor(() => expect(found[0].current).toBeNull());
    expect(found.map(({ current }) => current)).toEqual([null, null, null]);
  });
});
