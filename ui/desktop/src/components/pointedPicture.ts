import { toastError } from '../toasts';
import { localFileBasename } from './artifacts/artifactFileLinks';
import { askAboutPicture, copyPicture } from './artifacts/viewers/shownPicture';
import { VIEWER_COPY } from './artifacts/viewers/viewerCopy';

/**
 * A picture in an answer, a tool's output or a document (`utils/pictureMark.ts`). It has no text
 * to select, so its right-click menu asks about the picture, or copies it.
 */
export type PointedPicture = {
  image: HTMLImageElement;
  title: string;
  path?: string;
  url?: string;
};

/**
 * The picture a right click landed on: itself, or the one its button shows. Null when the
 * selection runs over it, because then the click is about what is selected.
 */
export function pictureAt(hit: Element): PointedPicture | null {
  const image =
    hit.closest('img[data-picture]') ??
    hit.closest('button,a[href]')?.querySelector('img[data-picture]');
  if (!(image instanceof HTMLImageElement)) return null;
  const selection = image.ownerDocument.getSelection();
  if (selection && !selection.isCollapsed && selection.getRangeAt(0).intersectsNode(image))
    return null;
  const { picturePath: path, pictureUrl: url } = image.dataset;
  return { image, title: image.alt || (path && localFileBasename(path)) || 'Picture', path, url };
}

export async function askAboutPointed(
  { image, title, path, url }: PointedPicture,
  sessionId: string,
  inConversation = false
): Promise<void> {
  const attached = await askAboutPicture(image, {
    sessionId,
    title,
    path: path ?? url,
    untrusted: url !== undefined,
    inConversation,
  }).catch(() => false);
  if (!attached) toastError({ title: VIEWER_COPY.couldNotAskPicture, msg: VIEWER_COPY.tryAgain });
}

export async function copyPointed({ image, path }: PointedPicture): Promise<void> {
  if (await copyPicture(path, image)) return;
  toastError({ title: VIEWER_COPY.couldNotCopyPicture, msg: VIEWER_COPY.tryAgain });
}
