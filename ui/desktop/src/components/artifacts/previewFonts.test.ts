import { describe, expect, it } from 'vitest';
import { sandboxFontStyles } from './previewFonts';

const facesIn = (css: string) =>
  [...css.matchAll(/@font-face\{font-family:"([^"]+)";(?:font-style:(\w+);)?/g)].map(
    ([, name, style = 'upright']) => `${name} ${style}`
  );

describe('sandboxFontStyles', () => {
  it.each([
    ['<p>Plain words</p>', ['Schibsted Grotesk upright']],
    ['<p>The <em>TP53</em> gene</p>', ['Schibsted Grotesk upright', 'Schibsted Grotesk italic']],
    [
      '<p>The <i class="g">MYC</i> gene</p>',
      ['Schibsted Grotesk upright', 'Schibsted Grotesk italic'],
    ],
    [
      '<span style="font-style: italic">E. coli</span>',
      ['Schibsted Grotesk upright', 'Schibsted Grotesk italic'],
    ],
    ['<img alt="A cell"><iframe></iframe>', ['Schibsted Grotesk upright']],
    ['<pre>x <- 1</pre>', ['Schibsted Grotesk upright', 'JetBrains Mono upright']],
  ])('gives %s the faces it uses and no more', (html, faces) => {
    expect(facesIn(sandboxFontStyles('parchment', html))).toEqual(faces);
  });

  it('sends a system font no face of its own', () => {
    expect(facesIn(sandboxFontStyles('alma-mater', '<em>TP53</em>'))).toEqual([]);
  });
});
