import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  guardedPicture,
  HIDE_PROTECTED_FIELDS,
  PICTURE_TRIES,
  RESTORE_PROTECTED_FIELDS,
  type PictureCdp,
} from './pictureGuard';

/**
 * A picture never shows a password, a code or a card number (context.md 4.4): checked on a fake
 * debugger whose frames are real jsdom documents, so the expressions the guard sends really run.
 * Live Electron runs (m9, m12) showed the same styles take effect in a main frame and in a
 * cross-site frame's own process.
 */

type FakeFrame = {
  id: string;
  url: string;
  /** The session that owns this frame's document; undefined for the page's own. */
  session?: string;
  parent?: string;
  doc: Document;
  realm: Record<PropertyKey, unknown>;
  /** The world never answers (a busy or hung frame). */
  silent?: boolean;
  /** The world answers, but only after this many ms. */
  lateMs?: number;
};

type Shot = { visible: Record<string, string>; ownerHidden: Record<string, boolean> };

function documentWith(html: string): Document {
  const doc = document.implementation.createHTMLDocument('frame');
  doc.body.innerHTML = html;
  return doc;
}

function run(expression: string, frame: FakeFrame): unknown {
  // The guard's expressions read `document` and `globalThis`; give them this frame's.
  return new Function('document', 'globalThis', `return ${expression};`)(frame.doc, frame.realm);
}

/** The globals an isolated world of the frame has. */
const realmOf = (doc: Document): Record<string, unknown> => ({
  document: doc,
  MutationObserver,
  getComputedStyle: window.getComputedStyle.bind(window),
  setTimeout: window.setTimeout.bind(window),
});

class FakeCdp implements PictureCdp {
  readonly frameSessions = new Map<string, string>();
  readonly frames = new Map<string, FakeFrame>();
  readonly sent: Array<{ method: string; session?: string }> = [];
  readonly shots: Shot[] = [];
  viewport = { clientWidth: 540, clientHeight: 800 };
  /** What each capture try does. */
  capture: Array<'ok' | 'fail' | 'hang'> = ['ok'];
  private worlds = new Map<number, string>();
  private nodes = new Map<number, Element>();
  private objects = new Map<string, Element>();
  private next = 1;

  add(frame: Omit<FakeFrame, 'realm'>): FakeFrame {
    const full = { ...frame, realm: realmOf(frame.doc) };
    this.frames.set(frame.id, full);
    if (frame.session) this.frameSessions.set(frame.id, frame.session);
    return full;
  }

  private tree(rootId: string): unknown {
    const root = this.frames.get(rootId)!;
    const children = [...this.frames.values()].filter((frame) => frame.parent === rootId);
    return {
      frame: { id: root.id, url: root.url },
      childFrames: children.map((child) => this.tree(child.id)),
    };
  }

  /** The closed shadow roots of the page, which only the debugger sees. */
  readonly closed = new Map<Element, ShadowRoot>();

  private pierced(node: Node): unknown {
    const id = this.next++;
    if (node.nodeType === 1) this.nodes.set(id, node as Element);
    const shut = this.closed.get(node as Element);
    return {
      backendNodeId: id,
      nodeType: node.nodeType,
      nodeName: node.nodeName,
      children: [...node.childNodes].map((child) => this.pierced(child)),
      shadowRoots: shut
        ? [{ ...(this.pierced(shut) as object), shadowRootType: 'closed' }]
        : undefined,
    };
  }

  /** Whether a protected field of `frameId` would draw its text in a picture now. */
  private visibleText(frame: FakeFrame): string {
    return [...frame.doc.querySelectorAll('input')]
      .filter((input) => input.style.getPropertyValue('color') !== 'transparent')
      .map((input) => input.value)
      .join(',');
  }

  async send<T>(
    method: string,
    params: Record<string, unknown> = {},
    session?: string
  ): Promise<T> {
    this.sent.push({ method, session });
    const answer = (value: unknown) => value as T;
    switch (method) {
      case 'Page.getLayoutMetrics':
        return answer({ cssLayoutViewport: this.viewport });
      case 'Page.getFrameTree': {
        const root = [...this.frames.values()].find((frame) =>
          session ? frame.session === session : !frame.parent
        )!;
        return answer({ frameTree: this.tree(root.id) });
      }
      case 'Page.createIsolatedWorld': {
        const frame = this.frames.get(String(params.frameId))!;
        if (frame.silent) return new Promise<T>(() => undefined);
        if (frame.lateMs) await new Promise((resolve) => setTimeout(resolve, frame.lateMs));
        const id = this.next++;
        this.worlds.set(id, frame.id);
        return answer({ executionContextId: id });
      }
      case 'Runtime.evaluate': {
        const frame = this.frames.get(this.worlds.get(Number(params.contextId))!)!;
        return answer({ result: { value: run(String(params.expression), frame) } });
      }
      case 'DOM.getDocument': {
        const root = [...this.frames.values()].find((frame) =>
          session ? frame.session === session : !frame.parent
        )!;
        if (root.silent) return new Promise<T>(() => undefined);
        return answer({ root: this.pierced(root.doc) });
      }
      case 'DOM.getFrameOwner': {
        const frame = this.frames.get(String(params.frameId))!;
        const parent = this.frames.get(frame.parent!)!;
        const owner = parent.doc.querySelector(`iframe[data-frame="${frame.id}"]`)!;
        const id = this.next++;
        this.nodes.set(id, owner);
        return answer({ backendNodeId: id });
      }
      case 'DOM.resolveNode': {
        const objectId = `obj-${this.next++}`;
        this.objects.set(objectId, this.nodes.get(Number(params.backendNodeId))!);
        return answer({ object: { objectId } });
      }
      case 'Runtime.callFunctionOn': {
        const element = this.objects.get(String(params.objectId))!;
        const args = ((params.arguments as Array<{ value: unknown }>) ?? []).map((a) => a.value);
        const home = [...this.frames.values()].find(
          (frame) => frame.doc === element.ownerDocument
        )!;
        const fn = new Function(
          'document',
          'globalThis',
          `return (${String(params.functionDeclaration)});`
        )(home.doc, home.realm);
        return answer({ result: { value: fn.apply(element, args) } });
      }
      case 'Page.captureScreenshot': {
        const mode = this.capture.shift() ?? 'fail';
        if (mode === 'hang') return new Promise<T>(() => undefined);
        if (mode === 'fail') throw new Error('Unable to capture screenshot');
        const shot: Shot = { visible: {}, ownerHidden: {} };
        for (const frame of this.frames.values()) {
          shot.visible[frame.id] = this.visibleText(frame);
          if (frame.parent) {
            const owner = this.frames
              .get(frame.parent)!
              .doc.querySelector<HTMLElement>(`iframe[data-frame="${frame.id}"]`)!;
            shot.ownerHidden[frame.id] = owner.style.getPropertyValue('visibility') === 'hidden';
          }
        }
        this.shots.push(shot);
        return answer({ data: Buffer.from('png').toString('base64') });
      }
      default:
        throw new Error(`unexpected ${method}`);
    }
  }
}

const open = { tier: 'private' as const, closedFrame: () => false, deadlineMs: 6_000 };

function pageWithFields(): FakeCdp {
  const cdp = new FakeCdp();
  const main = cdp.add({
    id: 'main',
    url: 'https://lab.test/',
    doc: documentWith(`
      <input id="user" value="ada">
      <input type="password" value="hunter2" style="width: 10px">
      <input autocomplete="one-time-code" value="123456">
      <input autocomplete="cc-number" value="4111111111111111">
      <input autocomplete="section-pay billing cc-csc" value="999">
      <iframe data-frame="child"></iframe>
    `),
  });
  const host = main.doc.createElement('div');
  main.doc.body.append(host);
  host.attachShadow({ mode: 'open' }).innerHTML = '<input type="password" value="shadowed">';
  return cdp;
}

afterEach(() => {
  vi.useRealTimers();
});

describe('the field styles', () => {
  it('hide every protected kind, open shadow roots included, and put the old style back', () => {
    const cdp = pageWithFields();
    const frame = cdp.frames.get('main')!;
    const before = [...frame.doc.querySelectorAll('input')].map((input) =>
      input.getAttribute('style')
    );
    // Four in the document and one in an open shadow root.
    expect(run(HIDE_PROTECTED_FIELDS, frame)).toBe(5);
    const shadowed = frame.doc.querySelector('div')!.shadowRoot!.querySelector('input')!;
    expect(shadowed.style.getPropertyValue('color')).toBe('transparent');
    const inputs = [...frame.doc.querySelectorAll('input')];
    expect(inputs[0].style.getPropertyValue('color')).toBe('');
    for (const input of inputs.slice(1)) {
      expect(input.style.getPropertyValue('color')).toBe('transparent');
      expect(input.style.getPropertyPriority('color')).toBe('important');
    }
    // Running it again counts each field once.
    expect(run(HIDE_PROTECTED_FIELDS, frame)).toBe(5);
    expect(run(RESTORE_PROTECTED_FIELDS, frame)).toBe(5);
    expect(inputs.map((input) => input.getAttribute('style'))).toEqual(before);
    expect(shadowed.hasAttribute('style')).toBe(false);
    expect(frame.realm[Symbol.for('biorouter.pictureGuard')]).toBeUndefined();
  });
});

describe('guardedPicture', () => {
  it('takes the picture with every protected field drawing nothing, then restores them', async () => {
    const cdp = pageWithFields();
    cdp.add({
      id: 'child',
      url: 'https://pay.test/card',
      parent: 'main',
      session: 'oopif-1',
      doc: documentWith('<input type="password" value="frame-secret">'),
    });
    const png = await guardedPicture(cdp, open);
    expect(png).not.toBeNull();
    expect(cdp.shots[0].visible).toEqual({ main: 'ada', child: '' });
    // The cross-site frame was guarded through its own session.
    expect(cdp.sent).toContainEqual({ method: 'Runtime.evaluate', session: 'oopif-1' });
    // After the picture the person's page is as it was.
    const main = cdp.frames.get('main')!.doc;
    expect(main.querySelector('input[type=password]')!.getAttribute('style')).toBe('width: 10px');
    expect(main.querySelector('input[autocomplete=one-time-code]')!.hasAttribute('style')).toBe(
      false
    );
    expect(cdp.frames.get('child')!.doc.querySelector('input')!.hasAttribute('style')).toBe(false);
  });

  it('shows ordinary fields a form guards with new-password, and hides a password shown as text', async () => {
    const cdp = new FakeCdp();
    const main = cdp.add({
      id: 'main',
      url: 'https://redcap.test/',
      doc: documentWith(`
        <label for="quality">Quality</label>
        <input id="quality" autocomplete="new-password" value="7">
        <label for="pw">Study word</label><input id="pw" type="password" value="invented-9">
        <label for="pin">PIN</label><input id="pin" value="0000">
        <div id="host"></div>
      `),
    });
    // The first look remembers the password input; then a Show button turns it into text.
    expect(run(HIDE_PROTECTED_FIELDS, main)).toBe(2);
    run(RESTORE_PROTECTED_FIELDS, main);
    main.doc.getElementById('pw')!.setAttribute('type', 'text');
    const shut = main.doc.getElementById('host')!.attachShadow({ mode: 'closed' });
    shut.innerHTML = '<input type="password" value="shut-in"><input id="grade" value="3">';
    cdp.closed.set(main.doc.getElementById('host')!, shut);
    let shutStyles: string[] = [];
    const capture = cdp.send.bind(cdp);
    cdp.send = async (method, params, session) => {
      if (method === 'Page.captureScreenshot') {
        shutStyles = [...shut.querySelectorAll('input')].map((el) => el.style.color);
      }
      return capture(method, params, session);
    };
    expect(await guardedPicture(cdp, open)).not.toBeNull();
    expect(cdp.shots[0].visible.main).toBe('7');
    expect(shutStyles).toEqual(['transparent', '']);
    expect(shut.querySelector('input')!.hasAttribute('style')).toBe(false);
  });

  it('gives no picture when the page tree cannot be read', async () => {
    const cdp = pageWithFields();
    const send = cdp.send.bind(cdp);
    cdp.send = async (method, params, session) => {
      if (method === 'DOM.getDocument') throw new Error('no');
      return send(method, params, session);
    };
    expect(await guardedPicture(cdp, open)).toBeNull();
  });

  it('hides a frame that does not answer, from its parent, and shows it again', async () => {
    const cdp = pageWithFields();
    cdp.add({
      id: 'child',
      url: 'https://slow.test/',
      parent: 'main',
      session: 'oopif-2',
      silent: true,
      doc: documentWith('<input type="password" value="frame-secret">'),
    });
    const png = await guardedPicture(cdp, open);
    expect(png).not.toBeNull();
    expect(cdp.shots[0].ownerHidden.child).toBe(true);
    const owner = cdp.frames.get('main')!.doc.querySelector('iframe')!;
    expect(owner.hasAttribute('style')).toBe(false);
  });

  it('gives no picture when the main frame does not answer', async () => {
    const cdp = pageWithFields();
    cdp.frames.get('main')!.silent = true;
    expect(await guardedPicture(cdp, open)).toBeNull();
    expect(cdp.shots).toHaveLength(0);
  });

  it('puts a late frame back even when it answers after the picture', async () => {
    const cdp = pageWithFields();
    const child = cdp.add({
      id: 'child',
      url: 'https://late.test/',
      parent: 'main',
      session: 'oopif-3',
      lateMs: 700,
      doc: documentWith('<input type="password" value="frame-secret">'),
    });
    expect(await guardedPicture(cdp, open)).not.toBeNull();
    expect(cdp.shots[0].ownerHidden.child).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(child.doc.querySelector('input')!.hasAttribute('style')).toBe(false);
  });

  it('restores everything when the picture fails', async () => {
    const cdp = pageWithFields();
    cdp.capture = ['fail', 'fail', 'fail'];
    expect(await guardedPicture(cdp, open)).toBeNull();
    const password = cdp.frames.get('main')!.doc.querySelector('input[type=password]')!;
    expect(password.getAttribute('style')).toBe('width: 10px');
  });

  it(`tries ${PICTURE_TRIES} times, and a hung try counts as one`, async () => {
    vi.useFakeTimers();
    const cdp = pageWithFields();
    cdp.capture = ['hang', 'fail', 'ok'];
    const pending = guardedPicture(cdp, open);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(await pending).not.toBeNull();

    const never = pageWithFields();
    never.capture = ['fail', 'fail', 'fail', 'ok'];
    expect(await guardedPicture(never, open)).toBeNull();
    expect(never.sent.filter((s) => s.method === 'Page.captureScreenshot')).toHaveLength(3);
  });

  it('gives no picture of a view with no size', async () => {
    const cdp = pageWithFields();
    cdp.viewport = { clientWidth: 0, clientHeight: 0 };
    expect(await guardedPicture(cdp, open)).toBeNull();
    expect(cdp.sent.map((s) => s.method)).toEqual(['Page.getLayoutMetrics']);
  });

  it('hides a closed site’s frame with a public model, and not with a private one', async () => {
    const make = () => {
      const cdp = pageWithFields();
      cdp.add({
        id: 'child',
        url: 'https://ads.test/frame',
        parent: 'main',
        session: 'oopif-4',
        doc: documentWith('<p>an advert</p>'),
      });
      return cdp;
    };
    const closedFrame = (url: string) => url.startsWith('https://ads.test/');
    const publicCdp = make();
    await guardedPicture(publicCdp, { ...open, tier: 'public', closedFrame });
    expect(publicCdp.shots[0].ownerHidden.child).toBe(true);
    // A closed frame's own document is never touched, not even to guard it.
    expect(publicCdp.sent).not.toContainEqual({ method: 'Runtime.evaluate', session: 'oopif-4' });

    const privateCdp = make();
    await guardedPicture(privateCdp, { ...open, tier: 'private', closedFrame });
    expect(privateCdp.shots[0].ownerHidden.child).toBe(false);
  });

  it('never changes the view’s background throttling', async () => {
    const { readFileSync } = await import('node:fs');
    const { join } = await import('node:path');
    const source = readFileSync(join(__dirname, 'pictureGuard.ts'), 'utf8');
    const code = source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/.*$/gm, '');
    expect(code).not.toContain('setBackgroundThrottling');
    expect(code).not.toContain('capturePage');
  });
});
