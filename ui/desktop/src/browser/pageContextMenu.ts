import { app, Menu, MenuItem, type BrowserWindow, type WebContents } from 'electron';
import { randomBytes } from 'node:crypto';
import { promises as fs } from 'node:fs';
import path from 'node:path';
import { nativeLabel } from '../shortcuts/format';
import { MENU_KEYS } from '../shortcuts/menuKeys';
import { systemFromPlatform } from '../shortcuts/platform';
import { editMenuItems, type EditMenuItem } from '../utils/nativeContextMenu';

/**
 * A page's own menu in the Biorouter Browser (context.md 8). It is installed on every page view
 * where `embeddedBrowser.ts` makes one; the main window's own menu is another menu.
 *
 * | Under the pointer | Items |
 * |---|---|
 * | an editable field | the window's edit items (`editMenuItems`) |
 * | selected text | **Ask about it**, **Copy** |
 * | an image | **Ask about it**, **Copy** |
 * | anything else, or a password field | no menu |
 *
 * **Ask about it** fills the composer of the window that owns the page and never sends: it goes
 * to that window only, as `embedded-browser:ask`. It answers nothing about the site and works the
 * same on the agent's pages and hidden ones. An image is pictured from the page as drawn, into
 * the ordinary temp folder, and never fetched again.
 */

/** The parts of Electron's `ContextMenuParams` this menu reads. */
export type PageMenuParams = {
  x: number;
  y: number;
  selectionText?: string;
  isEditable?: boolean;
  mediaType?: string;
  hasImageContents?: boolean;
  formControlType?: string;
  /** Older Electron spelling of the field's type. */
  inputFieldType?: string;
};

export type PageAskPage = { viewId: string; title: string; url: string };

export type PageAsk = PageAskPage &
  ({ kind: 'text'; text: string } | { kind: 'image'; path: string; width: number; height: number });

export type PageMenuChoice = 'ask-text' | 'copy-text' | 'ask-image' | 'copy-image';

export type PageMenuItem =
  | { kind: 'edit'; item: EditMenuItem }
  | { kind: 'choice'; label: string; choice: PageMenuChoice };

/** At most this much selected text goes to the composer. */
export const ASK_TEXT_MAX_CHARS = 16_000;

function isPasswordField(params: PageMenuParams): boolean {
  return params.formControlType === 'input-password' || params.inputFieldType === 'password';
}

function isImage(params: PageMenuParams): boolean {
  return params.mediaType === 'image' || params.hasImageContents === true;
}

/** What the menu holds for this pointer, or nothing (no menu at all). */
export function pageMenuItems(
  params: PageMenuParams,
  system = systemFromPlatform(process.platform)
): PageMenuItem[] {
  if (isPasswordField(params)) return [];
  if (params.isEditable) {
    return editMenuItems(params, system).map((item) => ({ kind: 'edit', item }));
  }
  const ask = nativeLabel('Ask about it', MENU_KEYS.ask, system);
  const copy = nativeLabel('Copy', MENU_KEYS.copy, system);
  if (params.selectionText && params.selectionText.trim()) {
    return [
      { kind: 'choice', label: ask, choice: 'ask-text' },
      { kind: 'choice', label: copy, choice: 'copy-text' },
    ];
  }
  if (isImage(params)) {
    return [
      { kind: 'choice', label: ask, choice: 'ask-image' },
      { kind: 'choice', label: copy, choice: 'copy-image' },
    ];
  }
  return [];
}

/** The image's box under the pointer, clipped to the page's viewport, from an isolated world. */
const IMAGE_BOX_WORLD_ID = 1913;

function imageBoxScript(x: number, y: number): string {
  return `(() => {
    let el = document.elementFromPoint(${Math.round(x)}, ${Math.round(y)});
    while (el && el.shadowRoot && el.shadowRoot.elementFromPoint) {
      const inner = el.shadowRoot.elementFromPoint(${Math.round(x)}, ${Math.round(y)});
      if (!inner || inner === el) break;
      el = inner;
    }
    const image = el && el.closest ? el.closest('img, picture, svg, canvas, video') : null;
    const box = (image || el) && (image || el).getBoundingClientRect ? (image || el).getBoundingClientRect() : null;
    if (!box) return null;
    const left = Math.max(0, box.left), top = Math.max(0, box.top);
    const right = Math.min(innerWidth, box.right), bottom = Math.min(innerHeight, box.bottom);
    if (right - left < 1 || bottom - top < 1) return null;
    return { x: Math.floor(left), y: Math.floor(top), width: Math.ceil(right - left), height: Math.ceil(bottom - top) };
  })()`;
}

export type PageContextMenuDeps = {
  /** The window that owns the page, or null when the page is gone. */
  owner(): BrowserWindow | null;
  page(): PageAskPage;
  /** Send to the owning window only. */
  send(ask: PageAsk): void;
  /** Write a picture where the composer reads attachments; default: the ordinary temp folder. */
  writePicture?(png: Buffer): Promise<string>;
  /** Show the menu; default: Electron's `Menu`, popped up over the owning window. */
  popup?(
    items: Array<{ label: string; run: () => void } | EditMenuItem>,
    window: BrowserWindow
  ): void;
};

/** The ordinary temp folder for pasted pictures, 0700, the file 0600. */
async function writeToTemp(png: Buffer): Promise<string> {
  const dir = path.join(app.getPath('temp'), 'biorouter-pasted-images');
  await fs.mkdir(dir, { recursive: true, mode: 0o700 });
  const stat = await fs.lstat(dir);
  if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error('unsafe temp folder');
  const file = path.join(dir, `browser-ask-${randomBytes(6).toString('hex')}.png`);
  await fs.writeFile(file, png, { mode: 0o600, flag: 'wx' });
  return file;
}

function electronPopup(
  items: Array<{ label: string; run: () => void } | EditMenuItem>,
  window: BrowserWindow
): void {
  const menu = new Menu();
  for (const item of items) {
    if ('role' in item) menu.append(new MenuItem(item));
    else menu.append(new MenuItem({ label: item.label, click: () => item.run() }));
  }
  menu.popup({ window });
}

/** What one choice does. Exported for the tests, which inject the clipboard and the writer. */
export async function runPageMenuChoice(
  contents: Pick<WebContents, 'copy' | 'copyImageAt' | 'capturePage' | 'isDestroyed'> & {
    executeJavaScriptInIsolatedWorld: WebContents['executeJavaScriptInIsolatedWorld'];
  },
  choice: PageMenuChoice,
  params: PageMenuParams,
  deps: Pick<PageContextMenuDeps, 'page' | 'send'> & { writePicture(png: Buffer): Promise<string> }
): Promise<void> {
  if (contents.isDestroyed()) return;
  if (choice === 'copy-text') {
    contents.copy();
    return;
  }
  if (choice === 'copy-image') {
    contents.copyImageAt(Math.round(params.x), Math.round(params.y));
    return;
  }
  if (choice === 'ask-text') {
    const text = (params.selectionText ?? '').slice(0, ASK_TEXT_MAX_CHARS);
    if (text.trim()) deps.send({ ...deps.page(), kind: 'text', text });
    return;
  }
  const box = (await contents
    .executeJavaScriptInIsolatedWorld(IMAGE_BOX_WORLD_ID, [
      { code: imageBoxScript(params.x, params.y) },
    ])
    .catch(() => null)) as { x: number; y: number; width: number; height: number } | null;
  if (!box || box.width < 1 || box.height < 1) return;
  const image = await contents.capturePage(box).catch(() => null);
  if (!image || image.isEmpty()) return;
  const size = image.getSize();
  const file = await deps.writePicture(image.toPNG()).catch(() => null);
  if (!file) return;
  deps.send({ ...deps.page(), kind: 'image', path: file, width: size.width, height: size.height });
}

/** Install the page's own menu on one page view's web contents. */
export function attachPageContextMenu(contents: WebContents, deps: PageContextMenuDeps): void {
  contents.on('context-menu', (_event, raw) => {
    const params = raw as unknown as PageMenuParams;
    const items = pageMenuItems(params);
    const window = deps.owner();
    if (items.length === 0 || !window || window.isDestroyed()) return;
    const writePicture = deps.writePicture ?? writeToTemp;
    const shown = items.map((entry) =>
      entry.kind === 'edit'
        ? entry.item
        : {
            label: entry.label,
            run: () => {
              void runPageMenuChoice(contents, entry.choice, params, {
                page: deps.page,
                send: deps.send,
                writePicture,
              });
            },
          }
    );
    (deps.popup ?? electronPopup)(shown, window);
  });
}
