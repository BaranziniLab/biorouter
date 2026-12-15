import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { pdfPageLocator } from './pdfLocator';

describe('the page a PDF selection is on', () => {
  let root: HTMLDivElement;
  const selection = () => document.getSelection()!;
  const words = (page: number, line = 0) =>
    root.querySelectorAll(`[data-pdf-page="${page}"] span`)[line].firstChild!;

  beforeEach(() => {
    root = document.createElement('div');
    root.innerHTML =
      '<figure data-pdf-page="3"><div class="textLayer">' +
      '<span>alpha beta</span><span>omega</span></div></figure>' +
      // Drawn as a picture only: its words are not in the document.
      '<figure data-pdf-page="4"><div class="textLayer"></div></figure>' +
      '<figure data-pdf-page="5"><div class="textLayer"><span>gamma</span></div></figure>' +
      '<p>after the pages</p>';
    document.body.append(root);
  });

  afterEach(() => {
    selection().removeAllRanges();
    root.remove();
  });

  it('names one page, or the first and the last', () => {
    expect(pdfPageLocator(root)).toBe('');
    selection().setBaseAndExtent(words(3), 2, words(3), 2);
    expect(pdfPageLocator(root)).toBe('');
    selection().setBaseAndExtent(words(3), 0, words(3, 1), 5);
    expect(pdfPageLocator(root)).toBe(', page 3');
    selection().setBaseAndExtent(words(3), 6, words(5), 2);
    expect(pdfPageLocator(root)).toBe(', pages 3 to 5');
    // Dragged upwards: the same pages, in the document's order.
    selection().setBaseAndExtent(words(5), 2, words(3), 6);
    expect(pdfPageLocator(root)).toBe(', pages 3 to 5');
  });

  it('leaves out a page the selection touches and takes no words from', () => {
    // Where Chromium ends a drag that stops at page 5's first letter.
    selection().setBaseAndExtent(words(3, 1), 0, words(5), 0);
    expect(pdfPageLocator(root)).toBe(', page 3');
    // Started past page 3's last letter.
    selection().setBaseAndExtent(words(3, 1), 5, words(5), 5);
    expect(pdfPageLocator(root)).toBe(', page 5');
    // Ended on what follows the pages.
    selection().setBaseAndExtent(words(5), 0, root.querySelector('p')!, 0);
    expect(pdfPageLocator(root)).toBe(', page 5');
  });

  it('says nothing for text that is on no PDF page in the preview', () => {
    selection().selectAllChildren(root.querySelector('p')!);
    expect(pdfPageLocator(root)).toBe('');
    selection().selectAllChildren(words(3).parentElement!);
    expect(pdfPageLocator(null)).toBe('');
    expect(pdfPageLocator(document.createElement('div'))).toBe('');
  });
});
