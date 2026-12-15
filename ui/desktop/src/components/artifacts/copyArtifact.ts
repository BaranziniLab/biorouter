import type { Component } from '../../a2ui/protocol';
import type { ArtifactSource } from './artifactTypes';

/**
 * Copying a figure or a view, one way for the row above it in the chat and for the bar above it in
 * the side panel (artifacts.md 3.7).
 *
 * A picture is what is on screen: the compositor's own grab of the figure's box, so a zoom, a
 * held series or the open table is copied as it is seen. A table, code or a file excerpt is words,
 * and words are copied as words.
 */

const TEXT_VIEWS = new Set(['DataFrameViewer', 'CodePreview', 'ArtifactViewer', 'ParameterForm']);

const canCopyPictures = () => typeof window.electron?.copyRegion === 'function';

/** What Copy takes of one component of an answer's view. */
export const viewCopyKind = (component: string): 'picture' | 'text' =>
  canCopyPictures() && !TEXT_VIEWS.has(component) ? 'picture' : 'text';

/** What Copy puts on the clipboard. A browser cannot take a picture of a figure, so it copies text. */
export function artifactCopyKind(source: ArtifactSource): 'picture' | 'text' {
  if (source.kind === 'html') return viewCopyKind('Figure');
  if (source.kind !== 'view') return 'text';
  return viewCopyKind(source.surface.components.get(source.componentId)?.component ?? '');
}

/** One cell of a tab separated row. */
export const tsvCell = (value: unknown) => String(value ?? '').replace(/[\t\r\n]+/g, ' ');

/** The words of a native view: a table's rows, code as code, else its title and caption. */
export function viewText(item: Component, title = ''): string {
  const { component, columns, rows, code, content, description, summary, caption } = item;
  if (component === 'DataFrameViewer' && Array.isArray(columns) && Array.isArray(rows))
    return [columns, ...rows]
      .map((row) => (Array.isArray(row) ? row.map(tsvCell).join('\t') : ''))
      .join('\n');
  if (component === 'CodePreview' && typeof code === 'string') return code;
  if (component === 'ArtifactViewer' && typeof content === 'string' && content) return content;
  return [title, summary, description, caption]
    .filter((line): line is string => typeof line === 'string' && !!line.trim())
    .join('\n');
}

export async function copyText(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (window.electron?.copySelectedText) await window.electron.copySelectedText(text);
    else await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

const clips = (overflow: string) => /auto|scroll|hidden|clip/.test(overflow);

/** The part of `body` a person can see: inside every box around it that clips, and the window. */
export function visibleBox(body: HTMLElement) {
  const own = body.getBoundingClientRect();
  let left = Math.max(0, own.left);
  let top = Math.max(0, own.top);
  let right = Math.min(window.innerWidth, own.right);
  let bottom = Math.min(window.innerHeight, own.bottom);
  for (let box = body.parentElement; box && box !== document.body; box = box.parentElement) {
    const { overflowX, overflowY } = getComputedStyle(box);
    if (!clips(overflowX) && !clips(overflowY)) continue;
    const clip = box.getBoundingClientRect();
    if (clips(overflowX)) {
      left = Math.max(left, clip.left);
      right = Math.min(right, clip.right);
    }
    if (clips(overflowY)) {
      top = Math.max(top, clip.top);
      bottom = Math.min(bottom, clip.bottom);
    }
  }
  // Whole pixels inside the box: one that rounded outwards would be refused by the main process.
  const x = Math.ceil(left);
  const y = Math.ceil(top);
  const width = Math.floor(right) - x;
  const height = Math.floor(bottom) - y;
  return width > 0 && height > 0 ? { x, y, width, height } : null;
}

/** Two frames: one for the marked box to be styled, one for it to be painted. */
export const nextPaint = () =>
  new Promise<void>((resolve) => {
    const late = window.setTimeout(resolve, 250); // a window that paints nothing still goes on
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        window.clearTimeout(late);
        resolve();
      })
    );
  });

/**
 * Runs `take` with the figure in view and its host's own controls out of the way. A figure that
 * is partly above or below the edge is scrolled in first: half a figure is no picture.
 */
export async function withFigureInView<T>(
  body: HTMLElement,
  take: (box: NonNullable<ReturnType<typeof visibleBox>>) => Promise<T>
): Promise<T | null> {
  const block = body.closest<HTMLElement>('[data-figure-block]') ?? body;
  block.dataset.capturing = '';
  try {
    const seen = visibleBox(body);
    const own = body.getBoundingClientRect();
    if (!seen || seen.height < Math.floor(own.height) - 1)
      body.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
    await nextPaint();
    const box = visibleBox(body);
    return box ? await take(box) : null;
  } finally {
    delete block.dataset.capturing;
  }
}

/** True once the clipboard holds it. The caller says what happened; nothing is said here. */
export async function copyArtifact({
  kind,
  body,
  text,
}: {
  kind: 'picture' | 'text';
  body: HTMLElement;
  text(): string;
}): Promise<boolean> {
  const copyRegion = window.electron?.copyRegion;
  if (kind === 'text' || !copyRegion) return copyText(text());
  try {
    return (await withFigureInView(body, (box) => copyRegion(box))) === true;
  } catch {
    return false;
  }
}
