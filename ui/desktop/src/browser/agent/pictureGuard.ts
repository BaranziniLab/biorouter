import type { TabCdp } from './cdp';
import { fieldsInClosedRoots, type PiercedNode } from './closedRoots';
import { AGENT_WORLD, PROTECTED_FIELD_WORLD } from './protectedField';

/**
 * A picture of a page that never shows a password, a code or a card number (context.md 4.4).
 *
 * Before the picture, every protected field (`protectedField.ts`), and every text and box where
 * the page draws the value of one again, in every frame this page's debugger reaches (the main frame, its same-process frames and the flattened sessions of its
 * cross-site frames), closed shadow roots included, is made to draw nothing, from an isolated
 * world: `color`, `caret-color` and `-webkit-text-fill-color` transparent,
 * `-webkit-text-security: disc` and `text-shadow: none`, all important inline styles. A frame
 * that does not answer within 500 ms has its element hidden for the picture; when that cannot be
 * done either there is no picture. With a public model a frame of a site the rule closes is
 * hidden the same way. The old styles come back in a `finally`, also after an error.
 *
 * Pictures are CDP `Page.captureScreenshot` only, tried up to three times of 1.5 s each: a view
 * that stays hidden answers every other request (measured on Electron 39.8.10). Nothing here
 * changes the view's background throttling: on a view never shown, turning it off (or even
 * setting it on again) stopped every later picture from answering, while an untouched view
 * answers within the three tries.
 *
 * A page's own script can see the styles while the picture is taken. Nothing else changes.
 */

export type PictureCdp = Pick<TabCdp, 'send' | 'frameSessions'>;

export type GuardedPictureOptions = {
  tier: 'private' | 'public';
  /** With a public model: whether a frame at this address is closed to the model (4.4). */
  closedFrame(frameUrl: string): boolean;
  /** How long the whole picture may take, tries included. */
  deadlineMs: number;
  /** `Page.captureScreenshot` parameters (a clip, beyond the viewport); PNG by default. */
  params?: Record<string, unknown>;
};

export const PICTURE_FRAME_ANSWER_MS = 500;
export const PICTURE_TRY_MS = 1_500;
export const PICTURE_TRIES = 3;
const DOM_ANSWER_MS = 2_000;

/** Remembers one element's style and makes it draw nothing. */
const HIDE_ELEMENT = `const KEY = Symbol.for('biorouter.pictureGuard');
  const saved = globalThis[KEY] || (globalThis[KEY] = []);
  const hide = (el) => {
    if (saved.some((item) => item[0] === el)) return;
    saved.push([el, el.getAttribute('style')]);
    el.style.setProperty('color', 'transparent', 'important');
    el.style.setProperty('caret-color', 'transparent', 'important');
    el.style.setProperty('-webkit-text-fill-color', 'transparent', 'important');
    el.style.setProperty('-webkit-text-security', 'disc', 'important');
    el.style.setProperty('text-shadow', 'none', 'important');
    if (el.namespaceURI !== 'http://www.w3.org/1999/xhtml') el.style.setProperty('fill', 'transparent', 'important');
  };`;

/**
 * Hides every protected field of the document and its open shadow roots, and every other place
 * where the page itself draws what one of them holds; answers how many.
 */
export const HIDE_PROTECTED_FIELDS = `(() => {
  const rule = ${PROTECTED_FIELD_WORLD};
  const drawn = rule.drawn().nodes.map((node) => (node.nodeType === 1 ? node : node.parentElement));
  ${HIDE_ELEMENT}
  for (const el of [...rule.scan().elements, ...drawn]) if (el) hide(el);
  return saved.length;
})()`;

/** Hides `this`, a field inside a closed shadow root, when it is protected. */
const HIDE_IF_PROTECTED = `function () {
  const found = ${PROTECTED_FIELD_WORLD}.check(this);
  if (!found) return false;
  ${HIDE_ELEMENT}
  hide(this);
  return true;
}`;

/** Puts back every style `HIDE_PROTECTED_FIELDS` changed; answers how many. */
export const RESTORE_PROTECTED_FIELDS = `(() => {
  const KEY = Symbol.for('biorouter.pictureGuard');
  const saved = globalThis[KEY] || [];
  for (const [el, style] of saved) {
    // Read first: Chromium leaves an empty attribute behind for a style it has not written out.
    el.getAttribute('style');
    if (style === null) el.removeAttribute('style');
    else el.setAttribute('style', style);
  }
  delete globalThis[KEY];
  return saved.length;
})()`;

const HIDE_OWNER = `function () {
  const old = this.getAttribute('style');
  this.style.setProperty('visibility', 'hidden', 'important');
  return old;
}`;

const RESTORE_OWNER = `function (old) {
  this.getAttribute('style');
  if (old === null) this.removeAttribute('style');
  else this.setAttribute('style', old);
}`;

type FrameTreeNode = { frame: { id: string; url: string }; childFrames?: FrameTreeNode[] };

type PictureFrame = {
  frameId: string;
  url: string;
  /** The session that owns the frame's document; undefined for the page's own session. */
  session: string | undefined;
  /** The frame that holds its element, and that frame's session. Null for the main frame. */
  parentId: string | null;
  parentSession: string | undefined;
};

const TIMED_OUT = Symbol('timed out');

function within<T>(promise: Promise<T>, ms: number): Promise<T | typeof TIMED_OUT> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    promise,
    new Promise<typeof TIMED_OUT>((resolve) => {
      timer = setTimeout(() => resolve(TIMED_OUT), Math.max(0, ms));
    }),
  ]).finally(() => clearTimeout(timer));
}

/** Every frame of the page, parents before children, each with the session that reaches it. */
async function framesOf(cdp: PictureCdp): Promise<PictureFrame[] | null> {
  const out: PictureFrame[] = [];
  const walk = (
    node: FrameTreeNode,
    session: string | undefined,
    parentId: string | null,
    parentSession: string | undefined
  ) => {
    // A cross-site frame lives in its own session; its subtree is read from there.
    const own = parentId !== null ? cdp.frameSessions.get(node.frame.id) : undefined;
    const frameSession = own ?? session;
    out.push({
      frameId: node.frame.id,
      url: node.frame.url,
      session: frameSession,
      parentId,
      parentSession,
    });
    if (own) return;
    for (const child of node.childFrames ?? [])
      walk(child, frameSession, node.frame.id, frameSession);
  };
  const main = await cdp.send<{ frameTree: FrameTreeNode }>('Page.getFrameTree').catch(() => null);
  if (!main) return null;
  walk(main.frameTree, undefined, null, undefined);
  // Each cross-site frame's own subtree, from its session; a frame nested in one is found once
  // its parent's subtree has been read, so go round until nothing new turns up.
  const expanded = new Set<string>();
  for (let grew = true; grew; ) {
    grew = false;
    for (const [frameId, session] of cdp.frameSessions) {
      if (expanded.has(frameId) || !out.some((frame) => frame.frameId === frameId)) continue;
      expanded.add(frameId);
      grew = true;
      const tree = await cdp
        .send<{ frameTree: FrameTreeNode }>('Page.getFrameTree', {}, session)
        .catch(() => null);
      for (const child of tree?.frameTree.childFrames ?? []) walk(child, session, frameId, session);
    }
  }
  return out;
}

/** Each frame's form fields inside closed shadow roots, by frame id. Null when unreadable. */
async function closedFieldsOf(
  cdp: PictureCdp,
  frames: PictureFrame[]
): Promise<Map<string, number[]> | null> {
  const out = new Map<string, number[]>();
  // One tree per session, asked from the frame that session starts at.
  const tops = frames.filter(
    (frame) => frame.parentId === null || cdp.frameSessions.get(frame.frameId) === frame.session
  );
  for (const top of tops) {
    if (top.parentId !== null && top.session === undefined) continue;
    const tree = await within(
      cdp
        .send<{ root: PiercedNode }>('DOM.getDocument', { depth: -1, pierce: true }, top.session)
        .catch(() => null),
      DOM_ANSWER_MS
    );
    if (!tree || tree === TIMED_OUT) {
      // A cross-site frame that does not answer is hidden below; the page itself cannot be.
      if (top.parentId === null) return null;
      continue;
    }
    for (const field of fieldsInClosedRoots(tree.root)) {
      const frameId = field.frameId ?? top.frameId;
      out.set(frameId, [...(out.get(frameId) ?? []), field.backendNodeId]);
    }
  }
  return out;
}

async function isolatedWorld(
  cdp: PictureCdp,
  frameId: string,
  session: string | undefined
): Promise<number> {
  const world = await cdp.send<{ executionContextId: number }>(
    'Page.createIsolatedWorld',
    { frameId, worldName: AGENT_WORLD, grantUniveralAccess: false },
    session
  );
  return world.executionContextId;
}

/**
 * A picture of the page with its protected fields drawing nothing, or null (`no_capture`): the
 * view has no size, the main frame did not answer, a frame could be neither guarded nor hidden,
 * or no try gave a picture.
 */
export async function guardedPicture(
  cdp: PictureCdp,
  opts: GuardedPictureOptions
): Promise<Uint8Array | null> {
  const until = Date.now() + Math.max(0, opts.deadlineMs);
  const metrics = await cdp
    .send<{
      cssLayoutViewport?: { clientWidth: number; clientHeight: number };
      layoutViewport?: { clientWidth: number; clientHeight: number };
    }>('Page.getLayoutMetrics')
    .catch(() => null);
  const viewport = metrics?.cssLayoutViewport ?? metrics?.layoutViewport;
  if (!viewport || viewport.clientWidth < 1 || viewport.clientHeight < 1) return null;
  const frames = await framesOf(cdp);
  if (!frames) return null;
  const closedFields = await closedFieldsOf(cdp, frames);
  // A tree that cannot be read may hold a field in a closed shadow root.
  if (!closedFields) return null;

  const undo: Array<() => Promise<unknown>> = [];
  let finished = false;
  // A frame that answers after its 500 ms is put back at once: nothing stays hidden after the
  // picture, whenever the answer comes.
  const addUndo = (restore: () => Promise<unknown>) => {
    if (finished) void restore().catch(() => undefined);
    else undo.push(restore);
  };
  const hidden = new Set<string>();
  const worlds = new Map<string, number>();
  const worldFor = async (frameId: string, session: string | undefined) => {
    const known = worlds.get(frameId);
    if (known !== undefined) return known;
    const id = await isolatedWorld(cdp, frameId, session);
    worlds.set(frameId, id);
    return id;
  };
  const hideOwner = async (frame: PictureFrame): Promise<boolean> => {
    if (frame.parentId === null) return false;
    const answer = await within(
      (async () => {
        const owner = await cdp.send<{ backendNodeId: number }>(
          'DOM.getFrameOwner',
          { frameId: frame.frameId },
          frame.parentSession
        );
        const context = await worldFor(frame.parentId!, frame.parentSession);
        const resolved = await cdp.send<{ object: { objectId?: string } }>(
          'DOM.resolveNode',
          { backendNodeId: owner.backendNodeId, executionContextId: context },
          frame.parentSession
        );
        const objectId = resolved.object.objectId;
        if (!objectId) return false;
        const old = await cdp.send<{ result: { value?: string | null } }>(
          'Runtime.callFunctionOn',
          { objectId, functionDeclaration: HIDE_OWNER, returnByValue: true },
          frame.parentSession
        );
        const previous = old.result.value ?? null;
        addUndo(() =>
          cdp.send(
            'Runtime.callFunctionOn',
            { objectId, functionDeclaration: RESTORE_OWNER, arguments: [{ value: previous }] },
            frame.parentSession
          )
        );
        return true;
      })().catch(() => false),
      PICTURE_FRAME_ANSWER_MS
    );
    return answer === true;
  };

  try {
    for (const frame of frames) {
      if (frame.parentId !== null && hidden.has(frame.parentId)) {
        hidden.add(frame.frameId);
        continue;
      }
      if (frame.parentId !== null && opts.tier === 'public' && opts.closedFrame(frame.url)) {
        if (!(await hideOwner(frame))) return null;
        hidden.add(frame.frameId);
        continue;
      }
      const guarded = await within(
        (async () => {
          const context = await worldFor(frame.frameId, frame.session);
          const result = await cdp.send<{ result: { value?: unknown } }>(
            'Runtime.evaluate',
            { expression: HIDE_PROTECTED_FIELDS, contextId: context, returnByValue: true },
            frame.session
          );
          addUndo(() =>
            cdp.send(
              'Runtime.evaluate',
              { expression: RESTORE_PROTECTED_FIELDS, contextId: context, returnByValue: true },
              frame.session
            )
          );
          if (typeof result.result.value !== 'number') return false;
          for (const backendNodeId of closedFields.get(frame.frameId) ?? []) {
            const resolved = await cdp.send<{ object: { objectId?: string } }>(
              'DOM.resolveNode',
              { backendNodeId, executionContextId: context },
              frame.session
            );
            if (!resolved.object.objectId) return false;
            const one = await cdp.send<{ result: { value?: unknown } }>(
              'Runtime.callFunctionOn',
              {
                objectId: resolved.object.objectId,
                functionDeclaration: HIDE_IF_PROTECTED,
                returnByValue: true,
              },
              frame.session
            );
            if (typeof one.result.value !== 'boolean') return false;
          }
          return true;
        })().catch(() => false),
        PICTURE_FRAME_ANSWER_MS
      );
      if (guarded === true) continue;
      // The main frame cannot be hidden from its own picture.
      if (!(await hideOwner(frame))) return null;
      hidden.add(frame.frameId);
    }
    const params = { format: 'png', ...(opts.params ?? {}) };
    for (let attempt = 0; attempt < PICTURE_TRIES; attempt += 1) {
      const left = until - Date.now();
      if (left <= 0) break;
      const shot = await within(
        cdp.send<{ data?: string }>('Page.captureScreenshot', params).catch(() => null),
        Math.min(PICTURE_TRY_MS, left)
      );
      if (shot && shot !== TIMED_OUT && typeof shot.data === 'string' && shot.data.length > 0) {
        return Uint8Array.from(Buffer.from(shot.data, 'base64'));
      }
    }
    return null;
  } finally {
    finished = true;
    // Children first, so a frame's own styles come back before its element is shown again.
    for (const restore of undo.splice(0).reverse()) {
      await within(
        restore().catch(() => undefined),
        PICTURE_FRAME_ANSWER_MS
      );
    }
  }
}
